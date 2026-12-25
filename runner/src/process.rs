use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use crate::win32;

pub enum GameProcess {
    Child(Child),
    Owned(win32::OwnedProcess),
}

impl GameProcess {
    pub fn pid(&self) -> Option<u32> {
        match self {
            GameProcess::Child(c) => Some(c.id()),
            GameProcess::Owned(s) => s.pid(),
        }
    }

    pub fn creation_time(&self) -> Option<u64> {
        match self {
            GameProcess::Child(c) => win32::get_process_creation_time(c.id()),
            GameProcess::Owned(s) => s.creation_time(),
        }
    }

    pub fn wait(&mut self) {
        match self {
            GameProcess::Child(c) => {
                let _ = c.wait();
            }
            GameProcess::Owned(s) => s.wait(),
        }
    }

    pub fn has_exited(&mut self) -> bool {
        match self {
            GameProcess::Child(c) => matches!(c.try_wait(), Ok(Some(_))),
            GameProcess::Owned(s) => s.has_exited(),
        }
    }

    pub fn terminate(&mut self) -> Result<(), u32> {
        match self {
            GameProcess::Child(c) => match c.kill() {
                Ok(()) => Ok(()),
                Err(e) => Err(e.raw_os_error().unwrap_or(5) as u32),
            },
            GameProcess::Owned(s) => s.terminate(),
        }
    }
}

pub struct Logger {
    path: PathBuf,
}

impl Logger {
    pub fn new(runner_dir: &Path) -> Self {
        let path = runner_dir.join("runner.log");
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > 256 * 1024 {
                let _ = fs::remove_file(&path);
            }
        }
        Self { path }
    }

    pub fn log(&self, msg: &str) {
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

/// Spawns the game or its launcher, falling back to `ShellExecuteExW` if UAC elevation is required.
pub fn spawn_game_process(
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

pub fn quote_windows_arg(arg: &str) -> String {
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

pub fn join_windows_args(args: &[OsString]) -> String {
    args.iter()
        .map(|a| quote_windows_arg(&a.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_args_with_trailing_backslashes_and_quotes() {
        assert_eq!(quote_windows_arg("-dx11"), "-dx11");
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(quote_windows_arg(r"C:\My Dir\"), r#""C:\My Dir\\""#);
        assert_eq!(quote_windows_arg(r#"foo\"bar"#), r#""foo\\\"bar""#);
        assert_eq!(
            quote_windows_arg(r"C:\My Dir\sub\\"),
            r#""C:\My Dir\sub\\\\""#
        );
    }
}
