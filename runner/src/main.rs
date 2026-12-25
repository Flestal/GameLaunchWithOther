#![windows_subsystem = "windows"]

mod companion;
mod json;
mod process;
mod profile;
mod state;
mod win32;

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use companion::{
    close_launched_companions, collect_companions_handle, spawn_companions_async,
    CompanionLaunchHandle,
};
use process::{spawn_game_process, GameProcess, Logger};
use profile::GameProfile;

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

/// Decides whether a same-named launcher candidate process belongs to this game.
/// - Newly spawned PIDs match when their path matches (or as fallback if elevated query is denied).
/// - Preexisting PIDs (e.g., a launcher already sitting in the tray before Steam launch) match
///   ONLY when their image path is readable and explicitly matches this game's launcher path.
fn launcher_pid_matches_path(
    is_preexisting: bool,
    expected_path: &str,
    actual_path: Option<&str>,
) -> bool {
    if is_preexisting {
        actual_path.is_some_and(|act| launcher_paths_match(expected_path, act))
    } else {
        actual_path.map_or(true, |act| launcher_paths_match(expected_path, act))
    }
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
            .any(|pid| {
                let is_preexisting = preexisting_launcher_pids.contains(&pid);
                let actual = win32::get_process_image_path(pid);
                launcher_pid_matches_path(is_preexisting, expected_launcher_path, actual.as_deref())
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

        // Brief post-exit restart grace:
        // - If `waitWhileLauncherAlive` is enabled, check for up to 4s whether the launcher is
        //   still running or reappeared (e.g., hotfix/update reboot via launcher) or the game
        //   immediately restarted itself.
        // - Otherwise, check for up to 2.5s whether the target game restarted itself directly.
        let post_exit_grace = if profile.wait_while_launcher_alive {
            Duration::from_secs(4)
        } else {
            Duration::from_millis(2500)
        };
        let post_exit_deadline = Instant::now() + post_exit_grace;
        let mut should_continue_waiting = false;

        loop {
            if !find_matching_target_pids(target_exe, &expected_launcher_path, &preexisting_target_pids)
                .is_empty()
            {
                logger.log(&format!(
                    "Target game '{target_exe}' restarted shortly after exit; continuing to wait."
                ));
                should_continue_waiting = true;
                break;
            }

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
                    "Launcher '{launcher_exe_name}' is running after '{target_exe}' exited (update/hotfix/preprocess). Continuing to wait."
                ));
                should_continue_waiting = true;
                break;
            }

            if Instant::now() >= post_exit_deadline {
                break;
            }
            thread::sleep(Duration::from_millis(400));
        }

        if should_continue_waiting {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn preexisting_launcher_matches_only_when_path_explicitly_matches() {
        let steam_wf = r"E:\SteamLibrary\steamapps\common\Warframe\Tools\Launcher.exe";
        let local_wf = r"C:\Users\limes\AppData\Local\Warframe\Downloaded\Public\Tools\Launcher.exe";
        let other_game = r"D:\Games\Genshin\Launcher.exe";

        // Preexisting launcher in tray: matches same game, rejects other game AND unreadable elevated process
        assert!(launcher_pid_matches_path(true, steam_wf, Some(steam_wf)));
        assert!(launcher_pid_matches_path(true, steam_wf, Some(local_wf)));
        assert!(!launcher_pid_matches_path(true, steam_wf, Some(other_game)));
        assert!(!launcher_pid_matches_path(true, steam_wf, None));

        // Newly spawned launcher: keeps elevated None fallback, still rejects mismatched path
        assert!(launcher_pid_matches_path(false, steam_wf, None));
        assert!(launcher_pid_matches_path(false, steam_wf, Some(local_wf)));
        assert!(!launcher_pid_matches_path(false, steam_wf, Some(other_game)));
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
