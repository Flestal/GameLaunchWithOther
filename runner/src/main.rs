#![windows_subsystem = "windows"]

mod json;
mod profile;
mod win32;

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use profile::{CompanionApp, GameProfile};

enum GameProcess {
    Child(Child),
    Owned(win32::OwnedProcess),
}

impl GameProcess {
    fn pid(&self) -> Option<u32> {
        match self {
            GameProcess::Child(c) => Some(c.id()),
            GameProcess::Owned(s) => s.pid(),
        }
    }

    fn creation_time(&self) -> Option<u64> {
        match self {
            GameProcess::Child(c) => win32::get_process_creation_time(c.id()),
            GameProcess::Owned(s) => s.creation_time(),
        }
    }

    fn wait(&mut self) {
        match self {
            GameProcess::Child(c) => {
                let _ = c.wait();
            }
            GameProcess::Owned(s) => s.wait(),
        }
    }

    fn has_exited(&mut self) -> bool {
        match self {
            GameProcess::Child(c) => matches!(c.try_wait(), Ok(Some(_))),
            GameProcess::Owned(s) => s.has_exited(),
        }
    }

    fn terminate(&mut self) -> Result<(), u32> {
        match self {
            GameProcess::Child(c) => match c.kill() {
                Ok(()) => Ok(()),
                Err(e) => Err(e.raw_os_error().unwrap_or(5) as u32),
            },
            GameProcess::Owned(s) => s.terminate(),
        }
    }
}

struct LaunchedCompanion {
    name: String,
    track_exe_name: String,
    launch_key: String,
    explicit_process_name: bool,
    /// Retains the OS process handle while the game runs so Windows cannot recycle this PID.
    spawned_proc: Option<GameProcess>,
    /// `(pid, creation_time)` pairs reclaimed from a previous run via `runner_state.json`.
    reclaimed_pids: Vec<(u32, u64)>,
    preexisting_pids: HashSet<u32>,
    close_on_exit: bool,
    force_terminate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnerRef {
    pid: u32,
    created: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateEntry {
    pid: u32,
    created: u64,
    exe: String,
    launch_key: String,
    owners: Vec<OwnerRef>,
    closing_by: Option<OwnerRef>,
}

fn make_launch_key(path: &str, args: &str) -> String {
    format!(
        "{}|{}",
        path.trim().replace('/', "\\").to_ascii_lowercase(),
        args.trim().to_ascii_lowercase()
    )
}

fn state_entry_matches_launch_key(entry: &StateEntry, launch_key: &str) -> bool {
    entry.launch_key.is_empty() || entry.launch_key == launch_key
}

struct Logger {
    path: PathBuf,
}

impl Logger {
    fn new(runner_dir: &Path) -> Self {
        let path = runner_dir.join("runner.log");
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > 256 * 1024 {
                let _ = fs::remove_file(&path);
            }
        }
        Self { path }
    }

    fn log(&self, msg: &str) {
        let ts = win32::local_timestamp_string();
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "[{ts}] {msg}");
        }
    }
}

fn main() {
    let exe_path = env::current_exe().unwrap_or_else(|_| PathBuf::from("runner.exe"));
    let runner_dir = exe_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let logger = Logger::new(&runner_dir);

    let args: Vec<OsString> = env::args_os().collect();
    if args.len() < 3 {
        win32::show_info_message(
            "GameLaunchWithOther Runner",
            "이 실행 파일은 스팀 실행 옵션에서 호출하는 숨김 런처입니다.\n\n\
             사용 방법 (스팀 실행 옵션):\n\
             \"...\\runner.exe\" \"프로필ID\" %command%\n\n\
             설정은 GameLaunchWithOther.exe를 실행해서 구성하세요.",
        );
        return;
    }

    let profile_arg = args[1].to_string_lossy().to_string();
    let game_exe = &args[2];
    let game_args = &args[3..];

    let profile_path = GameProfile::resolve_profile_path(&runner_dir, &profile_arg);
    let profile = match GameProfile::load(&profile_path) {
        Ok(p) => {
            logger.log(&format!(
                "Loaded profile '{}' ({}) from {}",
                p.profile_id,
                p.game_name,
                profile_path.display()
            ));
            Some(p)
        }
        Err(e) => {
            logger.log(&format!("Profile load error: {e}. Launching game directly."));
            None
        }
    };

    // Always ensure the game itself still launches even if profile loading failed.
    let Some(profile) = profile else {
        if let Some(mut proc) = spawn_game_process(game_exe, game_args, &logger) {
            proc.wait();
        }
        return;
    };

    if profile.has_own_launcher {
        run_with_own_launcher(&runner_dir, &profile, game_exe, game_args, &logger);
    } else {
        run_direct_game(&runner_dir, &profile, game_exe, game_args, &logger);
    }
}

/// Spawns the game or its launcher, falling back to `ShellExecuteExW` if UAC elevation is required.
fn spawn_game_process(
    game_exe: &OsString,
    game_args: &[OsString],
    logger: &Logger,
) -> Option<GameProcess> {
    match Command::new(game_exe).args(game_args).spawn() {
        Ok(child) => Some(GameProcess::Child(child)),
        Err(e) => {
            logger.log(&format!(
                "Direct spawn failed for '{}' ({e}); retrying via ShellExecuteExW.",
                game_exe.to_string_lossy()
            ));
            let joined_args = join_windows_args(game_args);
            let game_exe_str = game_exe.to_string_lossy();
            match win32::shell_execute_process(&game_exe_str, &joined_args, "") {
                Ok(shell_proc) => Some(GameProcess::Owned(shell_proc)),
                Err(se) => {
                    logger.log(&format!("Failed to launch game: {se}"));
                    None
                }
            }
        }
    }
}

type CompanionLaunchHandle = thread::JoinHandle<(Vec<LaunchedCompanion>, HashSet<String>)>;

fn spawn_companions_async(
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

fn collect_companions_handle(
    handle: Option<CompanionLaunchHandle>,
) -> (Vec<LaunchedCompanion>, HashSet<String>) {
    handle
        .and_then(|h| h.join().ok())
        .unwrap_or_else(|| (Vec::new(), HashSet::new()))
}

fn run_direct_game(
    runner_dir: &Path,
    profile: &GameProfile,
    game_exe: &OsString,
    game_args: &[OsString],
    logger: &Logger,
) {
    // Launch companions asynchronously so a UAC prompt on an elevated companion never blocks starting the game.
    let companion_handle = Some(spawn_companions_async(runner_dir, &profile.companions));

    logger.log(&format!(
        "Launching direct game: {}",
        game_exe.to_string_lossy()
    ));

    let game_exe_str = game_exe.to_string_lossy().to_string();
    let game_exe_name = Path::new(game_exe)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let game_exe_lower = game_exe_name.to_ascii_lowercase();

    let preexisting_game_pids: HashSet<u32> = if game_exe_lower.ends_with(".exe") {
        win32::find_processes_by_name(&game_exe_name)
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut quick_exit = false;
    let mut game_pid: Option<u32> = None;
    let mut elapsed = Duration::ZERO;
    if let Some(mut proc) = spawn_game_process(game_exe, game_args, logger) {
        game_pid = proc.pid();
        let started_at = Instant::now();
        proc.wait();

        // Check briefly (up to 2.5s) if the game restarted itself (e.g., graphics settings change or DRM relaunch).
        if game_exe_lower.ends_with(".exe") {
            let restart_deadline = Instant::now() + Duration::from_millis(2500);
            let mut restarted = false;
            while Instant::now() < restart_deadline {
                let any_new = win32::find_processes_by_name(&game_exe_name)
                    .into_iter()
                    .any(|pid| {
                        !preexisting_game_pids.contains(&pid)
                            && target_pid_matches_game(pid, &game_exe_str)
                    });
                if any_new {
                    restarted = true;
                    break;
                }
                thread::sleep(Duration::from_millis(250));
            }

            if restarted {
                logger.log(&format!(
                    "Direct game '{game_exe_name}' restarted itself; continuing to wait until exit."
                ));
                win32::wait_for_process_name_exit_matching(&game_exe_name, |pid| {
                    !preexisting_game_pids.contains(&pid)
                        && target_pid_matches_game(pid, &game_exe_str)
                });
            }
        }

        elapsed = started_at.elapsed();
        logger.log(&format!(
            "Direct game exited after {:.1}s.",
            elapsed.as_secs_f64()
        ));
    }

    let (mut launched, skipped_running) = collect_companions_handle(companion_handle);

    if elapsed < Duration::from_secs(10) && game_pid.is_some() {
        quick_exit = true;
        logger.log("Direct game exited within 10s; recording quickExit hint (may use a launcher/wrapper).");
    } else if game_pid.is_some() {
        if let Some(folder) = extract_game_folder_hint(&game_exe_str) {
            let needle = format!("\\{folder}\\");
            // Exclude the game itself AND any companions we launched (e.g. mod tools living inside the game folder).
            let mut exclude_pids = HashSet::new();
            let mut exclude_exes = HashSet::new();
            if let Some(gp) = game_pid {
                exclude_pids.insert(gp);
            }
            if !game_exe_lower.is_empty() {
                exclude_exes.insert(game_exe_lower.clone());
            }
            for comp in &launched {
                if let Some(p) = comp.spawned_proc.as_ref().and_then(|pr| pr.pid()) {
                    exclude_pids.insert(p);
                }
                for &(p, _) in &comp.reclaimed_pids {
                    exclude_pids.insert(p);
                }
                if !comp.track_exe_name.is_empty() {
                    exclude_exes.insert(comp.track_exe_name.to_ascii_lowercase());
                }
            }
            if win32::has_other_exe_in_folder(&needle, &exclude_pids, &exclude_exes) {
                quick_exit = true;
                logger.log(&format!(
                    "Another .exe under game folder '{folder}' is running after direct game exited; recording quickExit hint."
                ));
            }
        }
    }

    close_launched_companions(
        runner_dir,
        &profile.profile_id,
        profile.close_grace_seconds,
        &mut launched,
        &skipped_running,
        quick_exit,
        logger,
    );
}

fn extract_game_folder_hint(path: &str) -> Option<String> {
    let normalized = path.replace('/', "\\").to_ascii_lowercase();
    // If under Steam's `steamapps\common\<GameFolder>\...`, use `<GameFolder>` directly.
    if let Some(idx) = normalized.find("\\steamapps\\common\\") {
        let rest = &normalized[idx + "\\steamapps\\common\\".len()..];
        if let Some(folder) = rest.split('\\').next() {
            if !folder.is_empty() && !folder.ends_with(".exe") {
                return Some(folder.to_string());
            }
        }
    }

    // Otherwise walk parent directories skipping generic launcher/binary folder names.
    let generic = [
        "tools", "bin", "bin64", "bin32", "launcher", "win64", "win32", "x64", "x86", "public",
        "downloaded", "game", "client",
    ];
    let parts: Vec<&str> = normalized.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    for &seg in parts[1..parts.len() - 1].iter().rev() {
        if !generic.contains(&seg) {
            return Some(seg.to_string());
        }
    }
    None
}

fn launcher_paths_match(expected_path: &str, actual_path: &str) -> bool {
    let exp = expected_path.trim().replace('/', "\\").to_ascii_lowercase();
    let act = actual_path.trim().replace('/', "\\").to_ascii_lowercase();
    if exp.is_empty() || act.is_empty() {
        return true;
    }
    if exp == act {
        return true;
    }
    // Support self-updating launchers that copy into AppData/Local/<GameFolder>/... (e.g., Warframe)
    // while rejecting unrelated games that happen to share a generic name like `Launcher.exe`.
    if let Some(folder) = extract_game_folder_hint(&exp) {
        let needle = format!("\\{folder}\\");
        if act.contains(&needle) {
            return true;
        }
    }
    false
}

fn is_launcher_still_alive(
    launcher_proc: &mut GameProcess,
    child_exited: &mut bool,
    launcher_exe_name: &str,
    expected_launcher_path: &str,
    preexisting_launcher_pids: &HashSet<u32>,
    logger: &Logger,
) -> bool {
    if !*child_exited && launcher_proc.has_exited() {
        *child_exited = true;
        logger.log("Initial launcher process exited.");
    }

    let same_name_alive = !launcher_exe_name.is_empty()
        && launcher_exe_name.to_ascii_lowercase().ends_with(".exe")
        && win32::find_processes_by_name(launcher_exe_name)
            .into_iter()
            .filter(|pid| !preexisting_launcher_pids.contains(pid))
            .any(|pid| match win32::get_process_image_path(pid) {
                Some(actual) => launcher_paths_match(expected_launcher_path, &actual),
                None => true, // Fallback when elevated launcher denies query access
            });

    !*child_exited || same_name_alive
}

fn target_pid_matches_game(pid: u32, expected_launcher_path: &str) -> bool {
    match win32::get_process_image_path(pid) {
        Some(actual) => launcher_paths_match(expected_launcher_path, &actual),
        // Fallback when anti-cheat blocks QueryFullProcessImageNameW
        None => true,
    }
}

fn find_matching_target_pids(
    target_exe: &str,
    expected_launcher_path: &str,
    preexisting_target_pids: &HashSet<u32>,
) -> Vec<u32> {
    win32::find_processes_by_name(target_exe)
        .into_iter()
        .filter(|&pid| {
            // Accept any newly-started target process (even if installed in a different folder from
            // the launcher), OR a preexisting one whose path matches this game's folder.
            !preexisting_target_pids.contains(&pid)
                || target_pid_matches_game(pid, expected_launcher_path)
        })
        .collect()
}

fn run_with_own_launcher(
    runner_dir: &Path,
    profile: &GameProfile,
    game_exe: &OsString,
    game_args: &[OsString],
    logger: &Logger,
) {
    let target_exe = profile.target_process_name.trim();
    let has_target = !target_exe.is_empty();

    let mut companion_handle: Option<CompanionLaunchHandle> = None;
    let mut companions_launched = false;

    if !has_target || !profile.launch_companions_when_target_starts {
        companion_handle = Some(spawn_companions_async(runner_dir, &profile.companions));
        companions_launched = true;
    }

    let launcher_exe_name = Path::new(game_exe)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let expected_launcher_path = game_exe.to_string_lossy().to_string();

    let preexisting_launcher_pids: HashSet<u32> = if !launcher_exe_name.is_empty()
        && launcher_exe_name.to_ascii_lowercase().ends_with(".exe")
    {
        win32::find_processes_by_name(&launcher_exe_name)
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let preexisting_target_pids: HashSet<u32> = if has_target {
        win32::find_processes_by_name(target_exe)
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    logger.log(&format!(
        "Launching game launcher: {} (launcher_exe='{}', target='{}', wait_while_launcher_alive={})",
        game_exe.to_string_lossy(),
        launcher_exe_name,
        target_exe,
        profile.wait_while_launcher_alive
    ));

    let spawn_time = Instant::now();
    let Some(mut launcher_proc) = spawn_game_process(game_exe, game_args, logger) else {
        let (mut launched, skipped_running) = collect_companions_handle(companion_handle);
        close_launched_companions(
            runner_dir,
            &profile.profile_id,
            profile.close_grace_seconds,
            &mut launched,
            &skipped_running,
            false,
            logger,
        );
        return;
    };

    if !has_target {
        logger.log("No targetProcessName configured for own-launcher game; skipping auto-close.");
        launcher_proc.wait();
        let _ = collect_companions_handle(companion_handle);
        return;
    }

    let configured_grace = Duration::from_secs(profile.launcher_grace_seconds);
    let mut child_exited = false;

    loop {
        let mut launcher_exited_at: Option<(Instant, Duration)> = None;
        let mut target_detected = false;

        loop {
            if !find_matching_target_pids(target_exe, &expected_launcher_path, &preexisting_target_pids)
                .is_empty()
            {
                target_detected = true;
                logger.log(&format!("Detected target game process '{target_exe}'."));
                break;
            }

            let launcher_alive = is_launcher_still_alive(
                &mut launcher_proc,
                &mut child_exited,
                &launcher_exe_name,
                &expected_launcher_path,
                &preexisting_launcher_pids,
                logger,
            );

            if launcher_alive {
                if launcher_exited_at.is_some() {
                    logger.log(&format!(
                        "Launcher process '{launcher_exe_name}' re-detected; resetting grace timer."
                    ));
                    launcher_exited_at = None;
                }
            } else {
                match launcher_exited_at {
                    None => {
                        let effective_grace = if spawn_time.elapsed() < Duration::from_secs(5) {
                            configured_grace.max(Duration::from_secs(180))
                        } else {
                            configured_grace
                        };
                        logger.log(&format!(
                            "Launcher exited; keeping companions alive and waiting up to {}s for '{target_exe}'.",
                            effective_grace.as_secs()
                        ));
                        launcher_exited_at = Some((Instant::now(), effective_grace));
                    }
                    Some((exited_at, effective_grace)) => {
                        if exited_at.elapsed() >= effective_grace {
                            logger.log(&format!(
                                "Target '{target_exe}' did not start within {}s grace period. Cleaning up.",
                                effective_grace.as_secs()
                            ));
                            break;
                        }
                    }
                }
            }

            thread::sleep(Duration::from_millis(500));
        }

        if !target_detected {
            break;
        }

        if !companions_launched && profile.launch_companions_when_target_starts {
            companion_handle = Some(spawn_companions_async(runner_dir, &profile.companions));
            companions_launched = true;
        }

        win32::wait_for_process_name_exit_matching(target_exe, |pid| {
            !preexisting_target_pids.contains(&pid)
                || target_pid_matches_game(pid, &expected_launcher_path)
        });
        logger.log(&format!("Target game '{target_exe}' exited."));

        // Some launchers (e.g., Warframe) invoke the game executable briefly during updates or
        // cache optimization while the launcher itself remains open. If configured and the launcher
        // is still running, return to waiting instead of closing companions prematurely.
        if profile.wait_while_launcher_alive
            && is_launcher_still_alive(
                &mut launcher_proc,
                &mut child_exited,
                &launcher_exe_name,
                &expected_launcher_path,
                &preexisting_launcher_pids,
                logger,
            )
        {
            logger.log(&format!(
                "Launcher '{launcher_exe_name}' is still running after '{target_exe}' exited (likely update/preprocess step). Continuing to wait."
            ));
            continue;
        }

        break;
    }

    let (mut launched, skipped_running) = collect_companions_handle(companion_handle);
    close_launched_companions(
        runner_dir,
        &profile.profile_id,
        profile.close_grace_seconds,
        &mut launched,
        &skipped_running,
        false,
        logger,
    );
}

fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }

    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                // Double all preceding backslashes, then escape the quote itself
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    // Double any trailing backslashes so they do not escape the closing quote
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn join_windows_args(args: &[OsString]) -> String {
    args.iter()
        .map(|a| quote_windows_arg(&a.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn launch_companions(
    runner_dir: &Path,
    companions: &[CompanionApp],
    logger: &Logger,
) -> (Vec<LaunchedCompanion>, HashSet<String>) {
    let mut launched = Vec::new();
    let mut skipped_running = HashSet::new();
    let (my_pid, my_created) = current_runner_identity();
    let mut deferred_wrapper_watches: Vec<(String, String, HashSet<u32>)> = Vec::new();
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
                if let Some(p) = pid {
                    claimed_this_run.insert(p);
                }
                if let (Some(p), Some(ct)) = (pid, proc.creation_time()) {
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
                if explicit_process_name && track_exe_name.to_ascii_lowercase().ends_with(".exe") {
                    deferred_wrapper_watches.push((
                        track_exe_name.clone(),
                        launch_key.clone(),
                        preexisting.clone(),
                    ));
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

    // For stub/wrapper companions (e.g. Discord `Update.exe --processStart Discord.exe`),
    // watch briefly in the background (0ms launch delay) and record the real spawned process PIDs
    // into `runner_state.json` so concurrent games and future runs recognize them cleanly.
    if !deferred_wrapper_watches.is_empty() {
        let dir_clone = runner_dir.to_path_buf();
        thread::spawn(move || {
            let log = Logger::new(&dir_clone);
            let mut pending = deferred_wrapper_watches;
            let deadline = Instant::now() + Duration::from_secs(15);
            while !pending.is_empty() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(500));
                let mut newly_found: Vec<(u32, u64, String, String)> = Vec::new();
                pending.retain(|(exe, key, pre)| {
                    let found: Vec<u32> = win32::find_processes_by_name(exe)
                        .into_iter()
                        .filter(|p| !pre.contains(p))
                        .collect();
                    if found.is_empty() {
                        true
                    } else {
                        for p in found {
                            if let Some(ct) = win32::get_process_creation_time(p) {
                                newly_found.push((p, ct, exe.clone(), key.clone()));
                            }
                        }
                        false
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

fn is_pid_same_instance(pid: u32, expected_created: u64) -> bool {
    win32::is_pid_running_with_creation_time(pid, expected_created)
}

fn filter_tracked_fallback_pids(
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

fn close_launched_companions(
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

fn current_runner_identity() -> (u32, u64) {
    let pid = std::process::id();
    let created = win32::get_process_creation_time(pid).unwrap_or(0);
    (pid, created)
}

fn add_owner(owners: &mut Vec<OwnerRef>, pid: u32, created: u64) {
    if pid == 0 || created == 0 {
        return;
    }
    if !owners.iter().any(|o| o.pid == pid && o.created == created) {
        owners.push(OwnerRef { pid, created });
    }
}

fn prune_dead_owners(owners: &mut Vec<OwnerRef>) {
    owners.retain(|o| is_pid_same_instance(o.pid, o.created));
}

fn has_other_live_owner(entry: &StateEntry, my_pid: u32, my_created: u64) -> bool {
    entry.owners.iter().any(|o| {
        !(o.pid == my_pid && o.created == my_created) && is_pid_same_instance(o.pid, o.created)
    })
}

fn is_actively_closing(entry: &StateEntry) -> bool {
    entry
        .closing_by
        .as_ref()
        .is_some_and(|c| is_pid_same_instance(c.pid, c.created))
}

fn state_file_path(runner_dir: &Path) -> PathBuf {
    runner_dir.join("runner_state.json")
}

fn parse_state_json(raw: &str) -> Vec<StateEntry> {
    let mut entries = Vec::new();
    let Ok(root) = json::parse(raw) else {
        return entries;
    };
    let Some(arr) = root.as_array() else {
        return entries;
    };
    for item in arr {
        if let Some(obj) = item.as_object() {
            let pid = obj.get("pid").and_then(json::JsonValue::as_u64).unwrap_or(0) as u32;
            let created = obj
                .get("created")
                .and_then(json::JsonValue::as_str)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let exe = obj
                .get("exe")
                .and_then(json::JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let launch_key = obj
                .get("launchKey")
                .and_then(json::JsonValue::as_str)
                .unwrap_or_default()
                .to_string();

            let mut owners = Vec::new();
            if let Some(o_arr) = obj.get("owners").and_then(json::JsonValue::as_array) {
                for o_val in o_arr {
                    if let Some(o_obj) = o_val.as_object() {
                        let opid = o_obj
                            .get("pid")
                            .and_then(json::JsonValue::as_u64)
                            .unwrap_or(0) as u32;
                        let ocreated = o_obj
                            .get("created")
                            .and_then(json::JsonValue::as_str)
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        add_owner(&mut owners, opid, ocreated);
                    }
                }
            } else {
                // Backward compatibility with legacy single-owner format
                let opid = obj
                    .get("ownerPid")
                    .and_then(json::JsonValue::as_u64)
                    .unwrap_or(0) as u32;
                let ocreated = obj
                    .get("ownerCreated")
                    .and_then(json::JsonValue::as_str)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                add_owner(&mut owners, opid, ocreated);
            }

            let closing_by = obj
                .get("closingBy")
                .and_then(json::JsonValue::as_object)
                .and_then(|cobj| {
                    let cpid = cobj.get("pid").and_then(json::JsonValue::as_u64).unwrap_or(0) as u32;
                    let ccreated = cobj
                        .get("created")
                        .and_then(json::JsonValue::as_str)
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    if cpid != 0 && ccreated != 0 {
                        Some(OwnerRef {
                            pid: cpid,
                            created: ccreated,
                        })
                    } else {
                        None
                    }
                });

            if pid != 0 && created != 0 {
                entries.push(StateEntry {
                    pid,
                    created,
                    exe,
                    launch_key,
                    owners,
                    closing_by,
                });
            }
        }
    }
    entries
}

fn serialize_state_json(entries: &[StateEntry]) -> String {
    let mut out = String::from("[\n");
    for (i, e) in entries.iter().enumerate() {
        out.push_str(&format!(
            "  {{\"pid\": {}, \"created\": \"{}\", \"exe\": {}, \"launchKey\": {}, \"closingBy\": ",
            e.pid,
            e.created,
            escape_json_str(&e.exe),
            escape_json_str(&e.launch_key)
        ));
        if let Some(ref c) = e.closing_by {
            out.push_str(&format!("{{\"pid\": {}, \"created\": \"{}\"}}", c.pid, c.created));
        } else {
            out.push_str("null");
        }
        out.push_str(", \"owners\": [");
        for (j, o) in e.owners.iter().enumerate() {
            if j > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("{{\"pid\": {}, \"created\": \"{}\"}}", o.pid, o.created));
        }
        out.push_str("]}");
        if i + 1 < entries.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

fn record_state_entry(
    entries: &mut Vec<StateEntry>,
    pid: u32,
    created: u64,
    exe: &str,
    launch_key: &str,
    owner_pid: u32,
    owner_created: u64,
) {
    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.pid == pid && e.created == created)
    {
        if existing.launch_key.is_empty() && !launch_key.is_empty() {
            existing.launch_key = launch_key.to_string();
        }
        add_owner(&mut existing.owners, owner_pid, owner_created);
        existing.closing_by = None;
    } else {
        let mut owners = Vec::new();
        add_owner(&mut owners, owner_pid, owner_created);
        entries.push(StateEntry {
            pid,
            created,
            exe: exe.to_string(),
            launch_key: launch_key.to_string(),
            owners,
            closing_by: None,
        });
    }
}

fn load_and_prune_state(runner_dir: &Path) -> Vec<StateEntry> {
    let path = state_file_path(runner_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    parse_state_json(&raw)
        .into_iter()
        .filter(|e| is_pid_same_instance(e.pid, e.created))
        .collect()
}

fn write_file_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".{}.tmp", std::process::id()));
    let tmp_path = PathBuf::from(tmp_os);
    fs::write(&tmp_path, content)?;
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

fn save_state(runner_dir: &Path, entries: &[StateEntry], logger: &Logger) {
    let path = state_file_path(runner_dir);
    if entries.is_empty() {
        let _ = fs::remove_file(&path);
        return;
    }
    if let Err(e) = write_file_atomic(&path, &serialize_state_json(entries)) {
        logger.log(&format!("Failed to write runner_state.json: {e}"));
    }
}

#[derive(Debug, Default, Clone)]
struct ProfileHints {
    unclosed_no_force: Vec<String>,
    terminate_failed: Vec<String>,
    quick_exit: bool,
}

impl ProfileHints {
    fn is_empty(&self) -> bool {
        self.unclosed_no_force.is_empty() && self.terminate_failed.is_empty() && !self.quick_exit
    }
}

fn push_unique_ci(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|x| x.eq_ignore_ascii_case(value)) {
        list.push(value.to_string());
    }
}

fn parse_hints_file(raw: &str) -> BTreeMap<String, ProfileHints> {
    let mut map = BTreeMap::new();
    let Ok(root) = json::parse(raw) else {
        return map;
    };
    let Some(obj) = root.as_object() else {
        return map;
    };

    for (k, v) in obj {
        let mut entry = ProfileHints::default();
        if let Some(arr) = v.as_array() {
            // Backward compatibility with legacy array format: {"ProfileId": ["App"]}
            for x in arr {
                if let Some(s) = x.as_str() {
                    push_unique_ci(&mut entry.unclosed_no_force, s);
                }
            }
        } else if let Some(hobj) = v.as_object() {
            if let Some(arr) = hobj.get("unclosedNoForce").and_then(json::JsonValue::as_array) {
                for x in arr {
                    if let Some(s) = x.as_str() {
                        push_unique_ci(&mut entry.unclosed_no_force, s);
                    }
                }
            }
            if let Some(arr) = hobj.get("terminateFailed").and_then(json::JsonValue::as_array) {
                for x in arr {
                    if let Some(s) = x.as_str() {
                        push_unique_ci(&mut entry.terminate_failed, s);
                    }
                }
            }
            if let Some(qe) = hobj.get("quickExit").and_then(json::JsonValue::as_bool) {
                entry.quick_exit = qe;
            }
        }
        if !entry.is_empty() {
            map.insert(k.clone(), entry);
        }
    }
    map
}

/// Persists (or clears) companion close & quick-exit hints into `runner_hints.json`.
fn update_unclosed_hints(
    runner_dir: &Path,
    profile_id: &str,
    unclosed_names: &[String],
    terminate_failed_names: &[String],
    skipped_running: &HashSet<String>,
    quick_exit: bool,
    logger: &Logger,
) {
    if profile_id.trim().is_empty() {
        return;
    }

    let _lock = win32::lock_state_mutex();
    let hints_path = runner_dir.join("runner_hints.json");
    let mut map = fs::read_to_string(&hints_path)
        .map(|raw| parse_hints_file(&raw))
        .unwrap_or_default();

    let mut merged = ProfileHints {
        quick_exit,
        ..ProfileHints::default()
    };
    if let Some(prev) = map.get(profile_id) {
        for name in &prev.unclosed_no_force {
            if skipped_running.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                push_unique_ci(&mut merged.unclosed_no_force, name);
            }
        }
        for name in &prev.terminate_failed {
            if skipped_running.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                push_unique_ci(&mut merged.terminate_failed, name);
            }
        }
    }

    for n in terminate_failed_names {
        push_unique_ci(&mut merged.terminate_failed, n);
    }
    for n in unclosed_names {
        if !merged
            .terminate_failed
            .iter()
            .any(|f| f.eq_ignore_ascii_case(n))
        {
            push_unique_ci(&mut merged.unclosed_no_force, n);
        }
    }

    if merged.is_empty() {
        map.remove(profile_id);
    } else {
        map.insert(profile_id.to_string(), merged);
    }

    if map.is_empty() {
        let _ = fs::remove_file(&hints_path);
        return;
    }

    let serialized = serialize_hints_json(&map);
    if let Err(e) = write_file_atomic(&hints_path, &serialized) {
        logger.log(&format!("Failed to write runner_hints.json: {e}"));
    }
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_json_str_array(vals: &[String]) -> String {
    let mut out = String::from("[");
    for (j, v) in vals.iter().enumerate() {
        if j > 0 {
            out.push_str(", ");
        }
        out.push_str(&escape_json_str(v));
    }
    out.push(']');
    out
}

fn serialize_hints_json(map: &BTreeMap<String, ProfileHints>) -> String {
    let mut out = String::from("{\n");
    for (i, (k, hints)) in map.iter().enumerate() {
        out.push_str("  ");
        out.push_str(&escape_json_str(k));
        out.push_str(": {\n    \"unclosedNoForce\": ");
        out.push_str(&format_json_str_array(&hints.unclosed_no_force));
        out.push_str(",\n    \"terminateFailed\": ");
        out.push_str(&format_json_str_array(&hints.terminate_failed));
        out.push_str(",\n    \"quickExit\": ");
        out.push_str(if hints.quick_exit { "true" } else { "false" });
        out.push_str("\n  }");
        if i + 1 < map.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_args_with_trailing_backslashes_and_quotes() {
        assert_eq!(quote_windows_arg("-dx11"), "-dx11");
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(
            quote_windows_arg(r"C:\My Dir\"),
            r#""C:\My Dir\\""#
        );
        assert_eq!(
            quote_windows_arg(r#"foo\"bar"#),
            r#""foo\\\"bar""#
        );
        assert_eq!(
            quote_windows_arg(r"C:\My Dir\sub\\"),
            r#""C:\My Dir\sub\\\\""#
        );
    }

    #[test]
    fn parses_legacy_and_structured_hints() {
        let legacy = r#"{"DD": ["Borderless Gaming"]}"#;
        let m1 = parse_hints_file(legacy);
        assert_eq!(m1["DD"].unclosed_no_force, vec!["Borderless Gaming"]);
        assert!(m1["DD"].terminate_failed.is_empty());

        let mut m2 = BTreeMap::new();
        m2.insert(
            "WF".to_string(),
            ProfileHints {
                unclosed_no_force: vec!["TrayTool".to_string()],
                terminate_failed: vec!["AdminTool".to_string()],
                quick_exit: true,
            },
        );
        let serialized = serialize_hints_json(&m2);
        let parsed = parse_hints_file(&serialized);
        assert_eq!(parsed["WF"].unclosed_no_force, vec!["TrayTool"]);
        assert_eq!(parsed["WF"].terminate_failed, vec!["AdminTool"]);
        assert!(parsed["WF"].quick_exit);
    }

    #[test]
    fn roundtrips_state_json_with_64bit_filetime_and_multi_owners() {
        let entries = vec![StateEntry {
            pid: 4242,
            created: 134_112_345_678_901_234,
            exe: "Theoros.exe".to_string(),
            launch_key: make_launch_key(r"C:\Tools\AutoHotkey.exe", "script1.ahk"),
            closing_by: Some(OwnerRef {
                pid: 9001,
                created: 134_112_345_678_000_001,
            }),
            owners: vec![
                OwnerRef {
                    pid: 9001,
                    created: 134_112_345_678_000_001,
                },
                OwnerRef {
                    pid: 9002,
                    created: 134_112_345_678_000_002,
                },
            ],
        }];
        let raw = serialize_state_json(&entries);
        let parsed = parse_state_json(&raw);
        assert_eq!(parsed, entries);

        // Legacy single-owner entries migrate cleanly
        let legacy = r#"[{"pid": 100, "created": "134112345678901234", "exe": "App.exe", "ownerPid": 77, "ownerCreated": "134112345678000099"}]"#;
        let parsed_legacy = parse_state_json(legacy);
        assert_eq!(parsed_legacy.len(), 1);
        assert_eq!(
            parsed_legacy[0].owners,
            vec![OwnerRef {
                pid: 77,
                created: 134_112_345_678_000_099
            }]
        );
        assert_eq!(parsed_legacy[0].launch_key, "");
        assert!(state_entry_matches_launch_key(&parsed_legacy[0], "any|key"));
        assert!(state_entry_matches_launch_key(
            &parsed[0],
            &make_launch_key(r"C:\Tools\AutoHotkey.exe", "script1.ahk")
        ));
        assert!(!state_entry_matches_launch_key(
            &parsed[0],
            &make_launch_key(r"C:\Tools\AutoHotkey.exe", "script2.ahk")
        ));
    }

    #[test]
    fn matches_launcher_paths_without_confusing_other_games() {
        let steam_wf = r"E:\SteamLibrary\steamapps\common\Warframe\Tools\Launcher.exe";
        let local_wf = r"C:\Users\limes\AppData\Local\Warframe\Downloaded\Public\Tools\Launcher.exe";
        let other_game = r"D:\Games\Genshin\Launcher.exe";

        assert!(launcher_paths_match(steam_wf, steam_wf));
        assert!(launcher_paths_match(steam_wf, local_wf));
        assert!(!launcher_paths_match(steam_wf, other_game));
    }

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

    #[test]
    fn filters_steam_session_env_vars() {
        assert!(win32::is_steam_session_env_var("SteamAppId"));
        assert!(win32::is_steam_session_env_var("SteamGameId"));
        assert!(win32::is_steam_session_env_var("SteamOverlayGameId"));
        assert!(win32::is_steam_session_env_var("STEAM_COMPAT_DATA_PATH"));
        assert!(!win32::is_steam_session_env_var("PATH"));
        assert!(!win32::is_steam_session_env_var("APPDATA"));
    }
}
