use std::fs;
use std::path::{Path, PathBuf};

use crate::json::{parse, JsonValue};

#[derive(Debug, Clone)]
pub struct CompanionApp {
    pub name: String,
    pub path: String,
    pub arguments: String,
    pub working_directory: String,
    pub process_name: String,
    pub enabled: bool,
    pub close_on_exit: bool,
    pub force_terminate: bool,
    pub skip_if_running: bool,
}

#[derive(Debug, Clone)]
pub struct GameProfile {
    pub profile_id: String,
    pub game_name: String,
    pub has_own_launcher: bool,
    pub target_process_name: String,
    pub launch_companions_when_target_starts: bool,
    pub wait_while_launcher_alive: bool,
    pub launcher_grace_seconds: u64,
    pub close_grace_seconds: u64,
    pub companions: Vec<CompanionApp>,
}

impl GameProfile {
    pub fn resolve_profile_path(runner_dir: &Path, arg: &str) -> PathBuf {
        let profiles_dir = runner_dir.join("profiles");
        let file_name = if arg.to_ascii_lowercase().ends_with(".json") {
            arg.to_string()
        } else {
            format!("{arg}.json")
        };
        let in_profiles = profiles_dir.join(&file_name);

        let looks_like_explicit_path = arg.contains('\\')
            || arg.contains('/')
            || arg.to_ascii_lowercase().ends_with(".json");

        if looks_like_explicit_path {
            let direct = PathBuf::from(arg);
            if direct.is_file() {
                return direct;
            }
        }

        // Always prefer `<runner_dir>/profiles/<id>.json` for plain profile IDs so an
        // extensionless file with the same name in the game's working directory is never misread.
        in_profiles
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read profile '{}': {e}", path.display()))?;
        Self::from_json_str(&raw)
    }

    pub fn from_json_str(raw: &str) -> Result<Self, String> {
        let root = parse(raw)?;
        let obj = root
            .as_object()
            .ok_or_else(|| "Profile root must be a JSON object".to_string())?;

        let get_str = |key: &str| -> String {
            obj.get(key)
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let get_bool = |key: &str, default: bool| -> bool {
            obj.get(key).and_then(JsonValue::as_bool).unwrap_or(default)
        };

        let mut companions = Vec::new();
        if let Some(arr) = obj.get("companions").and_then(JsonValue::as_array) {
            for item in arr {
                if let Some(cobj) = item.as_object() {
                    let c_str = |k: &str| -> String {
                        cobj.get(k)
                            .and_then(JsonValue::as_str)
                            .unwrap_or_default()
                            .to_string()
                    };
                    let c_bool = |k: &str, d: bool| -> bool {
                        cobj.get(k).and_then(JsonValue::as_bool).unwrap_or(d)
                    };
                    let path = c_str("path");
                    if path.trim().is_empty() {
                        continue;
                    }
                    companions.push(CompanionApp {
                        name: c_str("name"),
                        path,
                        arguments: c_str("arguments"),
                        working_directory: c_str("workingDirectory"),
                        process_name: normalize_exe_name(&c_str("processName")),
                        enabled: c_bool("enabled", true),
                        close_on_exit: c_bool("closeOnExit", true),
                        force_terminate: c_bool("forceTerminate", false),
                        skip_if_running: c_bool("skipIfRunning", true),
                    });
                }
            }
        }

        let grace = obj
            .get("launcherGraceSeconds")
            .and_then(JsonValue::as_u64)
            .unwrap_or(25)
            .clamp(3, 600);

        let close_grace = obj
            .get("closeGraceSeconds")
            .and_then(JsonValue::as_u64)
            .unwrap_or(5)
            .clamp(1, 60);

        Ok(GameProfile {
            profile_id: get_str("profileId"),
            game_name: get_str("gameName"),
            has_own_launcher: get_bool("hasOwnLauncher", false),
            target_process_name: normalize_exe_name(&get_str("targetProcessName")),
            launch_companions_when_target_starts: get_bool(
                "launchCompanionsWhenTargetStarts",
                false,
            ),
            wait_while_launcher_alive: get_bool("waitWhileLauncherAlive", true),
            launcher_grace_seconds: grace,
            close_grace_seconds: close_grace,
            companions,
        })
    }
}

pub fn normalize_exe_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Extract filename if user pasted a full path
    let file_part = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed);
    if file_part.to_ascii_lowercase().ends_with(".exe") {
        file_part.to_string()
    } else {
        format!("{file_part}.exe")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_target_process() {
        assert_eq!(normalize_exe_name("Warframe.x64"), "Warframe.x64.exe");
        assert_eq!(normalize_exe_name("Warframe.x64.exe"), "Warframe.x64.exe");
        assert_eq!(
            normalize_exe_name(r"C:\Games\Warframe\Warframe.x64.exe"),
            "Warframe.x64.exe"
        );
        assert_eq!(normalize_exe_name("   "), "");
    }

    #[test]
    fn parses_profile_json_with_process_name_and_force_terminate() {
        let json = r#"{
            "version": 1,
            "profileId": "DarkestDungeon",
            "gameName": "Darkest Dungeon",
            "hasOwnLauncher": true,
            "targetProcessName": "Warframe.x64",
            "launchCompanionsWhenTargetStarts": true,
            "launcherGraceSeconds": 30,
            "companions": [
                {
                    "name": "Discord",
                    "path": "C:\\Users\\test\\AppData\\Local\\Discord\\Update.exe",
                    "arguments": "--processStart Discord.exe",
                    "workingDirectory": "C:\\Users\\test\\AppData\\Local\\Discord",
                    "processName": "Discord",
                    "enabled": true,
                    "closeOnExit": true,
                    "forceTerminate": true,
                    "skipIfRunning": true
                },
                {
                    "name": "OBS",
                    "path": "C:\\OBS\\obs64.exe",
                    "enabled": true,
                    "closeOnExit": true
                }
            ]
        }"#;
        let p = GameProfile::from_json_str(json).unwrap();
        assert_eq!(p.profile_id, "DarkestDungeon");
        assert!(p.has_own_launcher);
        assert_eq!(p.target_process_name, "Warframe.x64.exe");
        assert!(p.launch_companions_when_target_starts);
        assert!(p.wait_while_launcher_alive);
        assert_eq!(p.launcher_grace_seconds, 30);
        assert_eq!(p.close_grace_seconds, 5);
        assert_eq!(p.companions.len(), 2);
        assert_eq!(p.companions[0].process_name, "Discord.exe");
        assert!(p.companions[0].force_terminate);
        assert_eq!(p.companions[1].process_name, "");
        assert!(!p.companions[1].force_terminate);
    }

    #[test]
    fn resolves_plain_profile_id_under_profiles_dir() {
        let runner_dir = Path::new(r"E:\Autorun");
        assert_eq!(
            GameProfile::resolve_profile_path(runner_dir, "Warframe"),
            PathBuf::from(r"E:\Autorun\profiles\Warframe.json")
        );
    }
}
