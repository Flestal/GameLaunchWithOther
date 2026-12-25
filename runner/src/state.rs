use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::json;
use crate::process::Logger;
use crate::win32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerRef {
    pub pid: u32,
    pub created: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateEntry {
    pub pid: u32,
    pub created: u64,
    pub exe: String,
    pub launch_key: String,
    pub owners: Vec<OwnerRef>,
    pub closing_by: Option<OwnerRef>,
}

pub fn make_launch_key(path: &str, args: &str) -> String {
    format!(
        "{}|{}",
        path.trim().replace('/', "\\").to_ascii_lowercase(),
        args.trim().to_ascii_lowercase()
    )
}

pub fn state_entry_matches_launch_key(entry: &StateEntry, launch_key: &str) -> bool {
    entry.launch_key.is_empty() || entry.launch_key == launch_key
}

pub fn is_pid_same_instance(pid: u32, expected_created: u64) -> bool {
    win32::is_pid_running_with_creation_time(pid, expected_created)
}

pub fn current_runner_identity() -> (u32, u64) {
    let pid = std::process::id();
    let created = win32::get_process_creation_time(pid).unwrap_or(0);
    (pid, created)
}

pub fn add_owner(owners: &mut Vec<OwnerRef>, pid: u32, created: u64) {
    if pid == 0 || created == 0 {
        return;
    }
    if !owners.iter().any(|o| o.pid == pid && o.created == created) {
        owners.push(OwnerRef { pid, created });
    }
}

pub fn prune_dead_owners(owners: &mut Vec<OwnerRef>) {
    owners.retain(|o| is_pid_same_instance(o.pid, o.created));
}

pub fn has_other_live_owner(entry: &StateEntry, my_pid: u32, my_created: u64) -> bool {
    entry.owners.iter().any(|o| {
        !(o.pid == my_pid && o.created == my_created) && is_pid_same_instance(o.pid, o.created)
    })
}

pub fn is_actively_closing(entry: &StateEntry) -> bool {
    entry
        .closing_by
        .as_ref()
        .is_some_and(|c| is_pid_same_instance(c.pid, c.created))
}

fn state_file_path(runner_dir: &Path) -> PathBuf {
    runner_dir.join("runner_state.json")
}

pub fn parse_state_json(raw: &str) -> Vec<StateEntry> {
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

pub fn serialize_state_json(entries: &[StateEntry]) -> String {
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

pub fn record_state_entry(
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

pub fn load_and_prune_state(runner_dir: &Path) -> Vec<StateEntry> {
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

pub fn save_state(runner_dir: &Path, entries: &[StateEntry], logger: &Logger) {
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
pub struct ProfileHints {
    pub unclosed_no_force: Vec<String>,
    pub terminate_failed: Vec<String>,
    pub quick_exit: bool,
}

impl ProfileHints {
    pub fn is_empty(&self) -> bool {
        self.unclosed_no_force.is_empty() && self.terminate_failed.is_empty() && !self.quick_exit
    }
}

fn push_unique_ci(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|x| x.eq_ignore_ascii_case(value)) {
        list.push(value.to_string());
    }
}

pub fn parse_hints_file(raw: &str) -> BTreeMap<String, ProfileHints> {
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
pub fn update_unclosed_hints(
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

pub fn serialize_hints_json(map: &BTreeMap<String, ProfileHints>) -> String {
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
}
