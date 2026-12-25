#![windows_subsystem = "windows"]

mod json;
mod profile;
mod win32;

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use profile::{CompanionApp, GameProfile};

struct LaunchedCompanion {
    name: String,
    exe_name: String,
    spawned_pid: Option<u32>,
    preexisting_pids: HashSet<u32>,
    close_on_exit: bool,
}

struct Logger {
    path: PathBuf,
}

impl Logger {
    fn new(runner_dir: &Path) -> Self {
        let path = runner_dir.join("runner.log");
        // Keep log small (< 256 KB)
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > 256 * 1024 {
                let _ = fs::remove_file(&path);
            }
        }
        Self { path }
    }

    fn log(&self, msg: &str) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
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
        let _ = spawn_and_wait_direct(game_exe, game_args, &logger);
        return;
    };

    if profile.has_own_launcher {
        run_with_own_launcher(&profile, game_exe, game_args, &logger);
    } else {
        run_direct_game(&profile, game_exe, game_args, &logger);
    }
}

fn spawn_and_wait_direct(game_exe: &OsString, game_args: &[OsString], logger: &Logger) -> Option<i32> {
    match Command::new(game_exe).args(game_args).spawn() {
        Ok(mut child) => child.wait().ok().and_then(|s| s.code()),
        Err(e) => {
            logger.log(&format!(
                "Failed to spawn game '{}': {e}",
                game_exe.to_string_lossy()
            ));
            None
        }
    }
}

fn run_direct_game(
    profile: &GameProfile,
    game_exe: &OsString,
    game_args: &[OsString],
    logger: &Logger,
) {
    let launched = launch_companions(&profile.companions, logger);

    logger.log(&format!(
        "Launching direct game: {}",
        game_exe.to_string_lossy()
    ));

    match Command::new(game_exe).args(game_args).spawn() {
        Ok(mut child) => {
            // Kernel WaitForSingleObject via std::process::Child::wait -> 0.00% CPU
            let _ = child.wait();
            logger.log("Direct game exited.");
        }
        Err(e) => {
            logger.log(&format!("Failed to launch game: {e}"));
        }
    }

    close_launched_companions(&launched, logger);
}

fn run_with_own_launcher(
    profile: &GameProfile,
    game_exe: &OsString,
    game_args: &[OsString],
    logger: &Logger,
) {
    let target_exe = profile.target_process_name.trim();
    let has_target = !target_exe.is_empty();

    let mut launched: Vec<LaunchedCompanion> = Vec::new();
    if !has_target || !profile.launch_companions_when_target_starts {
        launched = launch_companions(&profile.companions, logger);
    }

    let launcher_exe_name = Path::new(game_exe)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();

    let preexisting_launcher_pids: HashSet<u32> = if !launcher_exe_name.is_empty()
        && launcher_exe_name.to_ascii_lowercase().ends_with(".exe")
    {
        win32::find_processes_by_name(&launcher_exe_name)
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    logger.log(&format!(
        "Launching game launcher: {} (launcher_exe='{}', target='{}')",
        game_exe.to_string_lossy(),
        launcher_exe_name,
        target_exe
    ));

    let spawn_time = Instant::now();
    let mut launcher_child: Option<Child> = match Command::new(game_exe).args(game_args).spawn() {
        Ok(c) => Some(c),
        Err(e) => {
            logger.log(&format!(
                "Direct launcher spawn failed ({e}); retrying via ShellExecuteExW."
            ));
            let joined_args = join_windows_args(game_args);
            let game_exe_str = game_exe.to_string_lossy();
            match win32::shell_execute(&game_exe_str, &joined_args, "") {
                Ok(_) => None,
                Err(se) => {
                    logger.log(&format!("Failed to launch game launcher: {se}"));
                    close_launched_companions(&launched, logger);
                    return;
                }
            }
        }
    };

    if !has_target {
        // No target game process specified -> wait for launcher to exit, do NOT auto-close companions.
        logger.log("No targetProcessName configured for own-launcher game; skipping auto-close.");
        if let Some(mut child) = launcher_child {
            let _ = child.wait();
        }
        return;
    }

    // Phase 1: Wait for the actual game process to appear.
    // Many launchers (e.g., Steam bootstrapper -> updated Launcher.exe) spawn a new Launcher.exe PID
    // and exit the original child immediately. Track BOTH the spawned child PID and any newly-started
    // process matching `launcher_exe_name` so companions stay alive across launcher handoffs.
    let configured_grace = Duration::from_secs(profile.launcher_grace_seconds);
    let mut child_exited = launcher_child.is_none();
    let mut launcher_exited_at: Option<(Instant, Duration)> = None;
    let mut target_detected = false;

    loop {
        if !win32::find_processes_by_name(target_exe).is_empty() {
            target_detected = true;
            logger.log(&format!("Detected target game process '{target_exe}'."));
            break;
        }

        if !child_exited {
            if let Some(ref mut child) = launcher_child {
                if let Ok(Some(_)) = child.try_wait() {
                    child_exited = true;
                    logger.log("Initial launcher child process exited.");
                }
            }
        }

        let same_name_alive = !launcher_exe_name.is_empty()
            && launcher_exe_name.to_ascii_lowercase().ends_with(".exe")
            && win32::find_processes_by_name(&launcher_exe_name)
                .into_iter()
                .any(|pid| !preexisting_launcher_pids.contains(&pid));

        let launcher_alive = !child_exited || same_name_alive;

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
                    // If the initial launcher vanished in <5s with no same-name process running,
                    // it likely handed off to a differently-named launcher (e.g. EA/Ubisoft/stub);
                    // use a longer grace window so companions stay open while that launcher runs.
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
        close_launched_companions(&launched, logger);
        return;
    }

    // Phase 2: If configured to delay companions until target starts, launch them now.
    if profile.launch_companions_when_target_starts {
        launched = launch_companions(&profile.companions, logger);
    }

    // Phase 3: Wait for target game process to exit (0% CPU via WaitForSingleObject, fallback polling on anti-cheat).
    win32::wait_for_process_name_exit(target_exe);
    logger.log(&format!("Target game '{target_exe}' exited."));

    // Phase 4: Close only the companion apps that we started.
    close_launched_companions(&launched, logger);
}

fn join_windows_args(args: &[OsString]) -> String {
    args.iter()
        .map(|a| {
            let s = a.to_string_lossy();
            if s.is_empty() || s.contains([' ', '\t', '"']) {
                format!("\"{}\"", s.replace('"', "\\\""))
            } else {
                s.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn launch_companions(companions: &[CompanionApp], logger: &Logger) -> Vec<LaunchedCompanion> {
    let mut launched = Vec::new();

    for app in companions {
        if !app.enabled {
            continue;
        }
        let path = Path::new(&app.path);
        let exe_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        let preexisting: HashSet<u32> = if exe_name.to_ascii_lowercase().ends_with(".exe") {
            win32::find_processes_by_name(&exe_name)
                .into_iter()
                .collect()
        } else {
            HashSet::new()
        };

        if app.skip_if_running && !preexisting.is_empty() {
            logger.log(&format!(
                "Skipping companion '{}' ({exe_name}): already running.",
                app.name
            ));
            continue;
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

        let is_direct_exe = exe_name.to_ascii_lowercase().ends_with(".exe");
        let spawn_result = if is_direct_exe {
            let mut cmd = Command::new(&app.path);
            if !working_dir.is_empty() {
                cmd.current_dir(&working_dir);
            }
            if !app.arguments.trim().is_empty() {
                cmd.raw_arg(&app.arguments);
            }
            match cmd.spawn() {
                Ok(child) => Ok(Some(child.id())),
                Err(e) => {
                    // Fallback to ShellExecuteExW (handles UAC elevation error 740, etc.)
                    logger.log(&format!(
                        "Direct spawn failed for '{}' ({e}); retrying via ShellExecuteExW.",
                        app.name
                    ));
                    win32::shell_execute(&app.path, &app.arguments, &working_dir)
                }
            }
        } else {
            win32::shell_execute(&app.path, &app.arguments, &working_dir)
        };

        match spawn_result {
            Ok(pid) => {
                logger.log(&format!(
                    "Launched companion '{}' (pid={pid:?}, close_on_exit={}).",
                    app.name, app.close_on_exit
                ));
                launched.push(LaunchedCompanion {
                    name: app.name.clone(),
                    exe_name,
                    spawned_pid: pid,
                    preexisting_pids: preexisting,
                    close_on_exit: app.close_on_exit,
                });
            }
            Err(e) => {
                logger.log(&format!("Failed to launch companion '{}': {e}", app.name));
            }
        }
    }

    launched
}

fn close_launched_companions(launched: &[LaunchedCompanion], logger: &Logger) {
    let mut pids_to_close = HashSet::new();

    for item in launched {
        if !item.close_on_exit {
            continue;
        }

        if let Some(pid) = item.spawned_pid {
            if win32::is_pid_alive(pid) {
                pids_to_close.insert(pid);
            }
        }

        // Also catch newly spawned instances of the same executable (e.g., launcher/wrapper or Electron companions),
        // while strictly excluding any PIDs that were already running before launch.
        if item.exe_name.to_ascii_lowercase().ends_with(".exe") {
            for pid in win32::find_processes_by_name(&item.exe_name) {
                if !item.preexisting_pids.contains(&pid) {
                    pids_to_close.insert(pid);
                }
            }
        }

        logger.log(&format!("Queued companion '{}' for exit.", item.name));
    }

    if !pids_to_close.is_empty() {
        logger.log(&format!("Closing companion PIDs: {pids_to_close:?}"));
        win32::close_pids_gracefully(&pids_to_close, Duration::from_secs(3));
        logger.log("Companion cleanup complete.");
    }
}
