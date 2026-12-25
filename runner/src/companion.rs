use std::collections::HashSet;
use std::env;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::process::{GameProcess, Logger};
use crate::profile::CompanionApp;
use crate::state::{
    add_owner, current_runner_identity, has_other_live_owner, is_actively_closing,
    is_pid_same_instance, load_and_prune_state, make_launch_key, prune_dead_owners,
    record_state_entry, save_state, state_entry_matches_launch_key, update_unclosed_hints,
    OwnerRef, StateEntry,
};
use crate::win32;

pub struct LaunchedCompanion {
    pub name: String,
    pub track_exe_name: String,
    pub launch_key: String,
    pub explicit_process_name: bool,
    /// Retains the OS process handle while the game runs so Windows cannot recycle this PID.
    pub spawned_proc: Option<GameProcess>,
    /// `(pid, creation_time)` pairs reclaimed from a previous run via `runner_state.json`.
    pub reclaimed_pids: Vec<(u32, u64)>,
    pub preexisting_pids: HashSet<u32>,
    pub close_on_exit: bool,
    pub force_terminate: bool,
}

pub type CompanionLaunchHandle = thread::JoinHandle<(Vec<LaunchedCompanion>, HashSet<String>)>;

pub fn spawn_companions_async(
    runner_dir: &Path,
    companions: &[CompanionApp],
) -> CompanionLaunchHandle {
    let dir = runner_dir.to_path_buf();
    let apps = companions.to_vec();
    thread::spawn(move || {
        let log = Logger::new(&dir);
        launch_companions(&dir, &apps, &log)
    })
}

pub fn collect_companions_handle(
    handle: Option<CompanionLaunchHandle>,
) -> (Vec<LaunchedCompanion>, HashSet<String>) {
    handle
        .and_then(|h| h.join().ok())
        .unwrap_or_else(|| (Vec::new(), HashSet::new()))
}

enum DeferredWatch {
    /// Wrapper/stub app with an explicit `processName` (e.g. `Update.exe --processStart Discord.exe`).
    ExplicitTarget {
        exe: String,
        launch_key: String,
        preexisting: HashSet<u32>,
    },
    /// Direct `.exe` app that may self-update/relaunch into a new PID right after startup.
    /// Only triggers if the originally spawned `(orig_pid, orig_ct)` exits within the watch window.
    SelfRestart {
        orig_pid: u32,
        orig_ct: u64,
        exe: String,
        launch_key: String,
        preexisting: HashSet<u32>,
    },
}

pub fn launch_companions(
    runner_dir: &Path,
    companions: &[CompanionApp],
    logger: &Logger,
) -> (Vec<LaunchedCompanion>, HashSet<String>) {
    let mut launched = Vec::new();
    let mut skipped_running = HashSet::new();
    let (my_pid, my_created) = current_runner_identity();
    let mut deferred_watches: Vec<DeferredWatch> = Vec::new();
    let mut claimed_this_run: HashSet<u32> = HashSet::new();

    for app in companions {
        if !app.enabled {
            continue;
        }
        let path = Path::new(&app.path);
        let file_exe_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        let explicit_process_name = !app.process_name.trim().is_empty();
        let track_exe_name = if explicit_process_name {
            app.process_name.clone()
        } else {
            file_exe_name.clone()
        };
        let launch_key = make_launch_key(&app.path, &app.arguments);

        // Exclude PIDs we already launched or reclaimed in this run so multiple companions sharing
        // the same .exe with different arguments (e.g. two AutoHotkey scripts) don't collide.
        let mut preexisting: HashSet<u32> = if track_exe_name.to_ascii_lowercase().ends_with(".exe") {
            win32::find_processes_by_name(&track_exe_name)
                .into_iter()
                .filter(|p| !claimed_this_run.contains(p))
                .collect()
        } else {
            HashSet::new()
        };

        if app.skip_if_running && !preexisting.is_empty() {
            // Re-check runner_state.json in a loop (up to 65s, covering max closeGraceSeconds=60s)
            // while another live runner is actively closing this companion:
            // - Ignore PIDs recorded under a DIFFERENT launch_key (same exe, different args).
            // - If the closing runner died or gave up (cleared closingBy), reclaim immediately.
            // - If the companion process finishes exiting, break and launch a fresh instance.
            let mut reclaimed: Vec<(u32, u64)> = Vec::new();
            let mut shared_with_active_runner = false;
            let mut logged_closing_wait = false;
            let wait_deadline = Instant::now() + Duration::from_secs(65);

            loop {
                preexisting.retain(|&p| win32::is_pid_alive(p));
                if preexisting.is_empty() {
                    break;
                }

                let mut active_closing_pids: Vec<u32> = Vec::new();
                let mut different_key_pids: Vec<u32> = Vec::new();
                {
                    let _lock = win32::lock_state_mutex();
                    let mut state_entries = load_and_prune_state(runner_dir);
                    let mut state_changed = false;

                    for &pid in &preexisting {
                        if let Some(ct) = win32::get_process_creation_time(pid) {
                            if let Some(entry) = state_entries
                                .iter_mut()
                                .find(|e| e.pid == pid && e.created == ct)
                            {
                                if !state_entry_matches_launch_key(entry, &launch_key) {
                                    // Belongs to a different companion (same exe, different arguments)
                                    different_key_pids.push(pid);
                                    continue;
                                }
                                if is_actively_closing(entry) {
                                    active_closing_pids.push(pid);
                                    continue;
                                }
                                // Closer died or released closingBy -> clear stale marker and reclaim!
                                if entry.closing_by.is_some() {
                                    entry.closing_by = None;
                                }
                                prune_dead_owners(&mut entry.owners);
                                if has_other_live_owner(entry, my_pid, my_created) {
                                    shared_with_active_runner = true;
                                }
                                add_owner(&mut entry.owners, my_pid, my_created);
                                state_changed = true;
                                reclaimed.push((pid, ct));
                            }
                        }
                    }

                    if state_changed {
                        save_state(runner_dir, &state_entries, logger);
                    }
                }

                for pid in different_key_pids {
                    preexisting.remove(&pid);
                }

                if !reclaimed.is_empty() || active_closing_pids.is_empty() {
                    break;
                }

                if !logged_closing_wait {
                    logger.log(&format!(
                        "Companion '{}' (pids={active_closing_pids:?}) is currently being closed by another runner; waiting for exit or release.",
                        app.name
                    ));
                    logged_closing_wait = true;
                }

                if Instant::now() >= wait_deadline {
                    logger.log(&format!(
                        "Timed out waiting for companion '{}' close to finish.",
                        app.name
                    ));
                    break;
                }

                thread::sleep(Duration::from_millis(300));
            }

            if !reclaimed.is_empty() {
                for &(p, _) in &reclaimed {
                    claimed_this_run.insert(p);
                }
                if shared_with_active_runner {
                    logger.log(&format!(
                        "Shared active companion '{}' with another running game (pids={:?}, track='{}', close_on_exit={}, force_terminate={}).",
                        app.name,
                        reclaimed.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
                        track_exe_name,
                        app.close_on_exit,
                        app.force_terminate
                    ));
                } else {
                    logger.log(&format!(
                        "Reclaimed previously launched companion '{}' (pids={:?}, track='{}', close_on_exit={}, force_terminate={}).",
                        app.name,
                        reclaimed.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
                        track_exe_name,
                        app.close_on_exit,
                        app.force_terminate
                    ));
                }
                launched.push(LaunchedCompanion {
                    name: app.name.clone(),
                    track_exe_name,
                    launch_key,
                    explicit_process_name,
                    spawned_proc: None,
                    reclaimed_pids: reclaimed,
                    preexisting_pids: preexisting,
                    close_on_exit: app.close_on_exit,
                    force_terminate: app.force_terminate,
                });
                continue;
            }

            if !preexisting.is_empty() {
                logger.log(&format!(
                    "Skipping companion '{}' (track='{}'): already running (user-started).",
                    app.name, track_exe_name
                ));
                skipped_running.insert(app.name.clone());
                continue;
            }
            // All closing/other-key PIDs filtered out -> fall through to launch fresh!
        }

        let working_dir = if !app.working_directory.trim().is_empty()
            && Path::new(&app.working_directory).is_dir()
        {
            app.working_directory.clone()
        } else {
            path.parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        };

        let is_direct_exe = file_exe_name.to_ascii_lowercase().ends_with(".exe");
        let spawn_result: Result<GameProcess, String> = if is_direct_exe {
            // Launch detached under explorer.exe (with Steam session env vars stripped) so companion apps
            // are outside Steam's process tree / Job Object and never keep Steam stuck in "Running".
            match win32::spawn_detached_via_explorer(&app.path, &app.arguments, &working_dir) {
                Ok(proc) => Ok(GameProcess::Owned(proc)),
                Err(detached_err) => {
                    logger.log(&format!(
                        "Detached launch failed for '{}' ({detached_err}); falling back to direct/shell spawn.",
                        app.name
                    ));
                    let mut cmd = Command::new(&app.path);
                    if !working_dir.is_empty() {
                        cmd.current_dir(&working_dir);
                    }
                    if !app.arguments.trim().is_empty() {
                        cmd.raw_arg(&app.arguments);
                    }
                    for (k, _) in env::vars_os() {
                        let ks = k.to_string_lossy();
                        if win32::is_steam_session_env_var(&ks) {
                            cmd.env_remove(&k);
                        }
                    }
                    match cmd.spawn() {
                        Ok(child) => Ok(GameProcess::Child(child)),
                        Err(e) => {
                            logger.log(&format!(
                                "Direct spawn failed for '{}' ({e}); retrying via ShellExecuteExW.",
                                app.name
                            ));
                            win32::shell_execute_process(&app.path, &app.arguments, &working_dir)
                                .map(GameProcess::Owned)
                        }
                    }
                }
            }
        } else {
            win32::shell_execute_process(&app.path, &app.arguments, &working_dir)
                .map(GameProcess::Owned)
        };

        match spawn_result {
            Ok(proc) => {
                let pid = proc.pid();
                let created = proc.creation_time();
                if let Some(p) = pid {
                    claimed_this_run.insert(p);
                }
                if let (Some(p), Some(ct)) = (pid, created) {
                    let _lock = win32::lock_state_mutex();
                    let mut state_entries = load_and_prune_state(runner_dir);
                    record_state_entry(
                        &mut state_entries,
                        p,
                        ct,
                        &track_exe_name,
                        &launch_key,
                        my_pid,
                        my_created,
                    );
                    save_state(runner_dir, &state_entries, logger);
                }
                if track_exe_name.to_ascii_lowercase().ends_with(".exe") {
                    if explicit_process_name {
                        deferred_watches.push(DeferredWatch::ExplicitTarget {
                            exe: track_exe_name.clone(),
                            launch_key: launch_key.clone(),
                            preexisting: preexisting.clone(),
                        });
                    } else if let (Some(p), Some(ct)) = (pid, created) {
                        deferred_watches.push(DeferredWatch::SelfRestart {
                            orig_pid: p,
                            orig_ct: ct,
                            exe: track_exe_name.clone(),
                            launch_key: launch_key.clone(),
                            preexisting: preexisting.clone(),
                        });
                    }
                }
                logger.log(&format!(
                    "Launched companion '{}' (pid={pid:?}, track='{}', close_on_exit={}, force_terminate={}).",
                    app.name, track_exe_name, app.close_on_exit, app.force_terminate
                ));
                launched.push(LaunchedCompanion {
                    name: app.name.clone(),
                    track_exe_name,
                    launch_key,
                    explicit_process_name,
                    spawned_proc: Some(proc),
                    reclaimed_pids: Vec::new(),
                    preexisting_pids: preexisting,
                    close_on_exit: app.close_on_exit,
                    force_terminate: app.force_terminate,
                });
            }
            Err(e) => {
                logger.log(&format!("Failed to launch companion '{}': {e}", app.name));
            }
        }
    }

    // Watch briefly in the background (0ms launch delay) for:
    // 1. Wrapper/stub companions (`Update.exe --processStart Discord.exe`) spawning their real target exe.
    // 2. Direct `.exe` companions that exit and self-relaunch into a new PID (e.g. auto-updating tools).
    if !deferred_watches.is_empty() {
        let dir_clone = runner_dir.to_path_buf();
        let claimed_snapshot = claimed_this_run.clone();
        thread::spawn(move || {
            let log = Logger::new(&dir_clone);
            let mut pending = deferred_watches;
            let deadline = Instant::now() + Duration::from_secs(15);
            while !pending.is_empty() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(500));
                let mut newly_found: Vec<(u32, u64, String, String)> = Vec::new();
                pending.retain(|watch| match watch {
                    DeferredWatch::ExplicitTarget {
                        exe,
                        launch_key,
                        preexisting,
                    } => {
                        let found: Vec<u32> = win32::find_processes_by_name(exe)
                            .into_iter()
                            .filter(|p| !preexisting.contains(p) && !claimed_snapshot.contains(p))
                            .collect();
                        if found.is_empty() {
                            true
                        } else {
                            for p in found {
                                if let Some(ct) = win32::get_process_creation_time(p) {
                                    newly_found.push((p, ct, exe.clone(), launch_key.clone()));
                                }
                            }
                            false
                        }
                    }
                    DeferredWatch::SelfRestart {
                        orig_pid,
                        orig_ct,
                        exe,
                        launch_key,
                        preexisting,
                    } => {
                        // Only scan for a replacement PID if the originally spawned process exited.
                        if is_pid_same_instance(*orig_pid, *orig_ct) {
                            return true;
                        }
                        let found: Vec<u32> = win32::find_processes_by_name(exe)
                            .into_iter()
                            .filter(|p| {
                                *p != *orig_pid
                                    && !preexisting.contains(p)
                                    && !claimed_snapshot.contains(p)
                            })
                            .collect();
                        if found.is_empty() {
                            true
                        } else {
                            for p in found {
                                if let Some(ct) = win32::get_process_creation_time(p) {
                                    newly_found.push((p, ct, exe.clone(), launch_key.clone()));
                                }
                            }
                            false
                        }
                    }
                });

                if !newly_found.is_empty() {
                    let _lock = win32::lock_state_mutex();
                    let mut entries = load_and_prune_state(&dir_clone);
                    for (p, ct, exe, key) in newly_found {
                        // Do not claim a PID already recorded under a different companion's launchKey
                        let owned_by_other_key = entries.iter().any(|e| {
                            e.pid == p
                                && e.created == ct
                                && !e.launch_key.is_empty()
                                && e.launch_key != key
                        });
                        if !owned_by_other_key {
                            record_state_entry(&mut entries, p, ct, &exe, &key, my_pid, my_created);
                        }
                    }
                    save_state(&dir_clone, &entries, &log);
                }
            }
        });
    }

    (launched, skipped_running)
}

enum CloseTarget {
    /// Exact process handle owned by `LaunchedCompanion` (prevents PID reuse & avoids killing unrelated instances).
    DirectHandle {
        companion_idx: usize,
        pid: u32,
        force_terminate: bool,
    },
    /// Reclaimed `(pid, creation_time)` pairs verified right before WM_CLOSE and before TerminateProcess.
    ReclaimedPids {
        companion_idx: usize,
        pids: Vec<(u32, u64)>,
        force_terminate: bool,
    },
    /// Newly-spawned `(pid, creation_time)` pairs for wrapper/stub/multi-process companions
    /// (e.g. Discord Update.exe -> Discord.exe), verified before force-termination.
    TrackedPids {
        companion_idx: usize,
        pids: Vec<(u32, Option<u64>)>,
        force_terminate: bool,
    },
}

pub fn filter_tracked_fallback_pids(
    candidates: &[u32],
    preexisting: &HashSet<u32>,
    other_companion_pids: &HashSet<u32>,
    state_entries: &[StateEntry],
    my_launch_key: &str,
) -> Vec<u32> {
    let mut out = Vec::new();
    for &pid in candidates {
        if preexisting.contains(&pid) || other_companion_pids.contains(&pid) || out.contains(&pid) {
            continue;
        }
        let belongs_to_other_key = state_entries.iter().any(|e| {
            e.pid == pid && !e.launch_key.is_empty() && e.launch_key != my_launch_key
        });
        if belongs_to_other_key {
            continue;
        }
        out.push(pid);
    }
    out
}

pub fn close_launched_companions(
    runner_dir: &Path,
    profile_id: &str,
    close_grace_seconds: u64,
    launched: &mut [LaunchedCompanion],
    skipped_running: &HashSet<String>,
    quick_exit: bool,
    logger: &Logger,
) {
    let (my_pid, my_created) = current_runner_identity();
    let pre_close_state = {
        let _lock = win32::lock_state_mutex();
        let mut s = load_and_prune_state(runner_dir);
        for entry in &mut s {
            entry
                .owners
                .retain(|o| !(o.pid == my_pid && o.created == my_created));
            prune_dead_owners(&mut entry.owners);
        }
        save_state(runner_dir, &s, logger);
        s
    };

    let still_owned_by_other = |pid: u32, ct: Option<u64>| -> bool {
        pre_close_state.iter().any(|e| {
            e.pid == pid
                && ct.map_or(true, |c| e.created == c)
                && has_other_live_owner(e, my_pid, my_created)
        })
    };

    // Collect PIDs owned by each companion entry so fallback name matching for one companion
    // can never accidentally target a sibling companion sharing the same .exe with different args.
    let companion_owned_pids: Vec<HashSet<u32>> = launched
        .iter()
        .map(|item| {
            let mut set = HashSet::new();
            if let Some(pid) = item.spawned_proc.as_ref().and_then(|p| p.pid()) {
                set.insert(pid);
            }
            for &(pid, _) in &item.reclaimed_pids {
                set.insert(pid);
            }
            set
        })
        .collect();

    let mut targets: Vec<CloseTarget> = Vec::new();
    let mut all_wm_close_pids: HashSet<u32> = HashSet::new();

    for (idx, item) in launched.iter_mut().enumerate() {
        if !item.close_on_exit {
            continue;
        }

        let mut other_companion_pids: HashSet<u32> = HashSet::new();
        for (other_idx, pids) in companion_owned_pids.iter().enumerate() {
            if other_idx != idx {
                other_companion_pids.extend(pids.iter().copied());
            }
        }

        // If reclaimed/shared via `runner_state.json`, verify creation_time AND that no other active runner still owns it.
        if !item.reclaimed_pids.is_empty() {
            let mut alive_reclaimed: Vec<(u32, u64)> = Vec::new();
            for &(p, ct) in &item.reclaimed_pids {
                if !is_pid_same_instance(p, ct) {
                    continue;
                }
                if still_owned_by_other(p, Some(ct)) {
                    logger.log(&format!(
                        "Keeping shared companion '{}' (PID {p}) alive: still used by another active game.",
                        item.name
                    ));
                    continue;
                }
                alive_reclaimed.push((p, ct));
            }
            if !alive_reclaimed.is_empty() {
                for &(p, _) in &alive_reclaimed {
                    all_wm_close_pids.insert(p);
                }
                logger.log(&format!(
                    "Queued reclaimed companion '{}' (pids={:?}, force={}).",
                    item.name,
                    alive_reclaimed.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
                    item.force_terminate
                ));
                targets.push(CloseTarget::ReclaimedPids {
                    companion_idx: idx,
                    pids: alive_reclaimed,
                    force_terminate: item.force_terminate,
                });
            }
            continue;
        }

        // Check actual OS handle first (eliminates PID reuse race).
        let handle_alive = item
            .spawned_proc
            .as_mut()
            .is_some_and(|p| !p.has_exited());
        let root_pid = item.spawned_proc.as_ref().and_then(|p| p.pid());
        let root_created = item.spawned_proc.as_ref().and_then(|p| p.creation_time());

        if !item.explicit_process_name && handle_alive {
            if let Some(pid) = root_pid {
                if still_owned_by_other(pid, root_created) {
                    logger.log(&format!(
                        "Keeping shared companion '{}' (PID {pid}) alive: still used by another active game.",
                        item.name
                    ));
                    continue;
                }
                all_wm_close_pids.insert(pid);
                logger.log(&format!(
                    "Queued companion '{}' handle PID {pid} for exit (force={}).",
                    item.name, item.force_terminate
                ));
                targets.push(CloseTarget::DirectHandle {
                    companion_idx: idx,
                    pid,
                    force_terminate: item.force_terminate,
                });
                continue;
            }
        }

        // Wrapper/stub/multi-process matching:
        // 1. Prefer descendants of `root_pid` (via th32ParentProcessID) so we avoid closing
        //    unrelated instances of multi-process apps (e.g. Chrome) opened manually mid-game.
        // 2. Fall back to newly-started PIDs matching `track_exe_name` only when no descendants exist
        //    (e.g., stub exited and reparented the real app, like Squirrel Update.exe -> Discord.exe).
        let mut candidate_pids = Vec::new();
        if handle_alive {
            if let Some(pid) = root_pid {
                candidate_pids.push(pid);
            }
        }
        if item.track_exe_name.to_ascii_lowercase().ends_with(".exe") {
            let mut found_descendants = false;
            if let Some(rpid) = root_pid {
                let desc = win32::find_descendants_by_name(rpid, &item.track_exe_name);
                for pid in filter_tracked_fallback_pids(
                    &desc,
                    &item.preexisting_pids,
                    &other_companion_pids,
                    &pre_close_state,
                    &item.launch_key,
                ) {
                    if !candidate_pids.contains(&pid) {
                        candidate_pids.push(pid);
                        found_descendants = true;
                    }
                }
            }
            if !found_descendants {
                let by_name = win32::find_processes_by_name(&item.track_exe_name);
                for pid in filter_tracked_fallback_pids(
                    &by_name,
                    &item.preexisting_pids,
                    &other_companion_pids,
                    &pre_close_state,
                    &item.launch_key,
                ) {
                    if !candidate_pids.contains(&pid) {
                        candidate_pids.push(pid);
                    }
                }
            }
        }

        // If ANY process belonging to this multi-process companion is still owned by another active
        // runner, skip closing the ENTIRE companion so child processes aren't partially killed.
        let shared_with_other = candidate_pids.iter().any(|&pid| {
            let ct = if Some(pid) == root_pid {
                root_created
            } else {
                win32::get_process_creation_time(pid)
            };
            still_owned_by_other(pid, ct)
        });

        if shared_with_other {
            logger.log(&format!(
                "Keeping shared companion '{}' (pids={candidate_pids:?}) alive: still used by another active game.",
                item.name
            ));
            continue;
        }

        if !candidate_pids.is_empty() {
            let tracked_pairs: Vec<(u32, Option<u64>)> = candidate_pids
                .iter()
                .map(|&pid| {
                    let ct = if Some(pid) == root_pid {
                        root_created
                    } else {
                        win32::get_process_creation_time(pid)
                    };
                    (pid, ct)
                })
                .collect();
            for &pid in &candidate_pids {
                all_wm_close_pids.insert(pid);
            }
            logger.log(&format!(
                "Queued companion '{}' (track='{}', pids={candidate_pids:?}, force={}).",
                item.name, item.track_exe_name, item.force_terminate
            ));
            targets.push(CloseTarget::TrackedPids {
                companion_idx: idx,
                pids: tracked_pairs,
                force_terminate: item.force_terminate,
            });
        } else {
            logger.log(&format!(
                "No live PIDs found for companion '{}' (track='{}') during cleanup.",
                item.name, item.track_exe_name
            ));
        }
    }

    // Atomically re-check under the state mutex whether another game claimed any queued PID in the
    // brief gap before setting `closingBy`; drop any newly-shared PIDs from our shutdown targets.
    let mut newly_shared_pids: HashSet<u32> = HashSet::new();
    {
        let _lock = win32::lock_state_mutex();
        let mut s = load_and_prune_state(runner_dir);
        let mut changed = false;
        let closer = OwnerRef {
            pid: my_pid,
            created: my_created,
        };
        for entry in &mut s {
            if all_wm_close_pids.contains(&entry.pid) {
                prune_dead_owners(&mut entry.owners);
                if has_other_live_owner(entry, my_pid, my_created) {
                    newly_shared_pids.insert(entry.pid);
                } else if entry.closing_by.as_ref() != Some(&closer) {
                    entry.closing_by = Some(closer.clone());
                    changed = true;
                }
            }
        }
        if changed {
            save_state(runner_dir, &s, logger);
        }
    }

    if !newly_shared_pids.is_empty() {
        logger.log(&format!(
            "Skipping PIDs {newly_shared_pids:?}: claimed by another active game before close."
        ));
        for &pid in &newly_shared_pids {
            all_wm_close_pids.remove(&pid);
        }
        targets.retain_mut(|t| match t {
            CloseTarget::DirectHandle { pid, .. } => !newly_shared_pids.contains(pid),
            CloseTarget::ReclaimedPids { pids, .. } => {
                pids.retain(|(p, _)| !newly_shared_pids.contains(p));
                !pids.is_empty()
            }
            CloseTarget::TrackedPids { pids, .. } => {
                // Skip whole multi-process companion if any of its PIDs was claimed
                if pids.iter().any(|(p, _)| newly_shared_pids.contains(p)) {
                    for (p, _) in pids.iter() {
                        all_wm_close_pids.remove(p);
                    }
                    false
                } else {
                    true
                }
            }
        });
    }

    if targets.is_empty() {
        update_unclosed_hints(
            runner_dir,
            profile_id,
            &[],
            &[],
            skipped_running,
            quick_exit,
            logger,
        );
        return;
    }

    // Step 1: Send WM_CLOSE to visible windows; only fall back to hidden windows for apps with forceTerminate=true
    // so tray/hotkey internal windows are never left half-broken on apps with forceTerminate=false.
    let mut allow_hidden_fallback_pids: HashSet<u32> = HashSet::new();
    for t in &targets {
        match t {
            CloseTarget::DirectHandle {
                pid,
                force_terminate: true,
                ..
            } => {
                allow_hidden_fallback_pids.insert(*pid);
            }
            CloseTarget::ReclaimedPids {
                pids,
                force_terminate: true,
                ..
            } => {
                for &(p, _) in pids {
                    allow_hidden_fallback_pids.insert(p);
                }
            }
            CloseTarget::TrackedPids {
                pids,
                force_terminate: true,
                ..
            } => {
                for &(p, _) in pids {
                    allow_hidden_fallback_pids.insert(p);
                }
            }
            _ => {}
        }
    }
    win32::post_wm_close(&all_wm_close_pids, &allow_hidden_fallback_pids);

    // Step 2: Wait up to `close_grace_seconds` (default 5s, configurable per profile) across all targets.
    let deadline = Instant::now() + Duration::from_secs(close_grace_seconds.clamp(1, 60));
    loop {
        let any_alive = targets.iter().any(|t| match t {
            CloseTarget::DirectHandle { companion_idx, .. } => launched[*companion_idx]
                .spawned_proc
                .as_mut()
                .is_some_and(|p| !p.has_exited()),
            CloseTarget::ReclaimedPids { pids, .. } => pids
                .iter()
                .any(|&(p, ct)| is_pid_same_instance(p, ct)),
            CloseTarget::TrackedPids { pids, .. } => pids.iter().any(|&(p, ct)| match ct {
                Some(expected) => is_pid_same_instance(p, expected),
                None => win32::is_pid_alive(p),
            }),
        });

        if !any_alive || Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }

    // Step 3: Check final status per target, force-terminate only if enabled, and collect hints.
    let mut unclosed_no_force_names: Vec<String> = Vec::new();
    let mut terminate_failed_names: Vec<String> = Vec::new();
    let mut surviving_for_state: Vec<(u32, String, String)> = Vec::new();
    let mut closed_pids: HashSet<u32> = HashSet::new();

    for target in targets {
        match target {
            CloseTarget::DirectHandle {
                companion_idx,
                pid,
                force_terminate,
            } => {
                let item = &mut launched[companion_idx];
                let still_alive = item
                    .spawned_proc
                    .as_mut()
                    .is_some_and(|p| !p.has_exited());
                if !still_alive {
                    logger.log(&format!("Closed '{}' (PID {pid}) gracefully via WM_CLOSE.", item.name));
                    closed_pids.insert(pid);
                } else if !force_terminate {
                    logger.log(&format!(
                        "'{}' (PID {pid}) stayed running after WM_CLOSE (forceTerminate=false; likely tray app).",
                        item.name
                    ));
                    unclosed_no_force_names.push(item.name.clone());
                    surviving_for_state.push((pid, item.track_exe_name.clone(), item.launch_key.clone()));
                } else if let Some(proc) = item.spawned_proc.as_mut() {
                    match proc.terminate() {
                        Ok(()) => {
                            logger.log(&format!(
                                "Force-terminated '{}' (PID {pid}).",
                                item.name
                            ));
                            closed_pids.insert(pid);
                        }
                        Err(err) => {
                            logger.log(&format!(
                                "Failed to terminate '{}' (PID {pid}, win32_err={err}; err=5 means elevated/access denied).",
                                item.name
                            ));
                            terminate_failed_names.push(item.name.clone());
                            surviving_for_state.push((pid, item.track_exe_name.clone(), item.launch_key.clone()));
                        }
                    }
                }
            }
            CloseTarget::ReclaimedPids {
                companion_idx,
                pids,
                force_terminate,
            } => {
                let name = launched[companion_idx].name.clone();
                let track_exe = launched[companion_idx].track_exe_name.clone();
                let launch_key = launched[companion_idx].launch_key.clone();
                let mut remaining: Vec<(u32, u64)> = Vec::new();
                for (pid, ct) in pids {
                    if is_pid_same_instance(pid, ct) {
                        remaining.push((pid, ct));
                    } else {
                        closed_pids.insert(pid);
                    }
                }

                if remaining.is_empty() {
                    logger.log(&format!("Closed reclaimed '{name}' gracefully via WM_CLOSE."));
                } else if !force_terminate {
                    logger.log(&format!(
                        "Reclaimed '{name}' (PIDs {:?}) stayed running after WM_CLOSE (forceTerminate=false; likely tray app).",
                        remaining.iter().map(|(p, _)| *p).collect::<Vec<_>>()
                    ));
                    unclosed_no_force_names.push(name);
                    for (pid, _) in remaining {
                        surviving_for_state.push((pid, track_exe.clone(), launch_key.clone()));
                    }
                } else {
                    let mut any_failed = false;
                    for (pid, ct) in remaining {
                        // Re-verify creation_time immediately before TerminateProcess to rule out PID reuse
                        if !is_pid_same_instance(pid, ct) {
                            closed_pids.insert(pid);
                            continue;
                        }
                        match win32::terminate_pid(pid) {
                            Ok(()) => {
                                logger.log(&format!("Force-terminated reclaimed '{name}' (PID {pid})."));
                                closed_pids.insert(pid);
                            }
                            Err(err) => {
                                if !is_pid_same_instance(pid, ct) {
                                    // Process exited right as we terminated a sibling PID (e.g. err=87)
                                    logger.log(&format!("Reclaimed '{name}' (PID {pid}) already exited while closing."));
                                    closed_pids.insert(pid);
                                } else {
                                    logger.log(&format!(
                                        "Failed to terminate reclaimed '{name}' (PID {pid}, win32_err={err}; err=5 means elevated/access denied)."
                                    ));
                                    any_failed = true;
                                    surviving_for_state.push((pid, track_exe.clone(), launch_key.clone()));
                                }
                            }
                        }
                    }
                    if any_failed {
                        terminate_failed_names.push(name);
                    }
                }
            }
            CloseTarget::TrackedPids {
                companion_idx,
                pids,
                force_terminate,
            } => {
                let name = launched[companion_idx].name.clone();
                let track_exe = launched[companion_idx].track_exe_name.clone();
                let launch_key = launched[companion_idx].launch_key.clone();
                let mut remaining: Vec<(u32, Option<u64>)> = Vec::new();
                for (pid, ct) in pids {
                    let alive = match ct {
                        Some(expected) => is_pid_same_instance(pid, expected),
                        None => win32::is_pid_alive(pid),
                    };
                    if alive {
                        remaining.push((pid, ct));
                    } else {
                        closed_pids.insert(pid);
                    }
                }

                if remaining.is_empty() {
                    logger.log(&format!("Closed '{name}' gracefully via WM_CLOSE."));
                } else if !force_terminate {
                    logger.log(&format!(
                        "'{name}' (PIDs {:?}) stayed running after WM_CLOSE (forceTerminate=false; likely tray app).",
                        remaining.iter().map(|(p, _)| *p).collect::<Vec<_>>()
                    ));
                    unclosed_no_force_names.push(name);
                    for (pid, _) in remaining {
                        surviving_for_state.push((pid, track_exe.clone(), launch_key.clone()));
                    }
                } else {
                    let mut any_failed = false;
                    for (pid, ct) in remaining {
                        // Re-verify creation_time immediately before TerminateProcess to rule out PID reuse
                        if let Some(expected) = ct {
                            if !is_pid_same_instance(pid, expected) {
                                closed_pids.insert(pid);
                                continue;
                            }
                        }
                        match win32::terminate_pid(pid) {
                            Ok(()) => {
                                logger.log(&format!("Force-terminated '{name}' (PID {pid})."));
                                closed_pids.insert(pid);
                            }
                            Err(err) => {
                                let still_same = match ct {
                                    Some(expected) => is_pid_same_instance(pid, expected),
                                    None => win32::is_pid_alive(pid),
                                };
                                if !still_same {
                                    logger.log(&format!("'{name}' (PID {pid}) already exited while closing sibling process."));
                                    closed_pids.insert(pid);
                                } else {
                                    logger.log(&format!(
                                        "Failed to terminate '{name}' (PID {pid}, win32_err={err}; err=5 means elevated/access denied)."
                                    ));
                                    any_failed = true;
                                    surviving_for_state.push((pid, track_exe.clone(), launch_key.clone()));
                                }
                            }
                        }
                    }
                    if any_failed {
                        terminate_failed_names.push(name);
                    }
                }
            }
        }
    }

    // Record any surviving wrapped/tray PIDs into runner_state.json and prune closed/exited entries.
    // Remove this runner from `owners` while preserving any other active runners' ownership.
    {
        let _lock = win32::lock_state_mutex();
        let mut state_entries = load_and_prune_state(runner_dir);
        state_entries.retain(|e| !closed_pids.contains(&e.pid));
        for e in &mut state_entries {
            e.owners
                .retain(|o| !(o.pid == my_pid && o.created == my_created));
            prune_dead_owners(&mut e.owners);
            if e.closing_by
                .as_ref()
                .is_some_and(|c| c.pid == my_pid && c.created == my_created)
            {
                e.closing_by = None;
            }
        }
        for (pid, exe, launch_key) in surviving_for_state {
            if let Some(ct) = win32::get_process_creation_time(pid) {
                record_state_entry(&mut state_entries, pid, ct, &exe, &launch_key, 0, 0);
            }
        }
        save_state(runner_dir, &state_entries, logger);
    }

    update_unclosed_hints(
        runner_dir,
        profile_id,
        &unclosed_no_force_names,
        &terminate_failed_names,
        skipped_running,
        quick_exit,
        logger,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_sibling_companion_pids_with_different_launch_key() {
        let key_a = make_launch_key(r"C:\Tools\AutoHotkey.exe", "scriptA.ahk");
        let key_b = make_launch_key(r"C:\Tools\AutoHotkey.exe", "scriptB.ahk");

        let preexisting: HashSet<u32> = [100].into_iter().collect();
        let other_companion_pids: HashSet<u32> = [200].into_iter().collect();
        let state_entries = vec![StateEntry {
            pid: 300,
            created: 134_112_345_678_000_000,
            exe: "AutoHotkey.exe".to_string(),
            launch_key: key_b.clone(),
            owners: Vec::new(),
            closing_by: None,
        }];

        // 100=preexisting, 200=owned by sibling companion in this run, 300=different launchKey in state, 400=valid match
        let filtered = filter_tracked_fallback_pids(
            &[100, 200, 300, 400],
            &preexisting,
            &other_companion_pids,
            &state_entries,
            &key_a,
        );
        assert_eq!(filtered, vec![400]);
    }
}
