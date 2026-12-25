#![allow(non_snake_case, non_camel_case_types, dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;

type HANDLE = *mut core::ffi::c_void;
type HWND = *mut core::ffi::c_void;
type HINSTANCE = *mut core::ffi::c_void;
type HKEY = *mut core::ffi::c_void;
type BOOL = i32;
type DWORD = u32;
type UINT = u32;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;
const TH32CS_SNAPPROCESS: DWORD = 0x0000_0002;
const SYNCHRONIZE: DWORD = 0x0010_0000;
const PROCESS_TERMINATE: DWORD = 0x0001;
const PROCESS_CREATE_PROCESS: DWORD = 0x0080;
const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;
const CREATE_UNICODE_ENVIRONMENT: DWORD = 0x0000_0400;
const EXTENDED_STARTUPINFO_PRESENT: DWORD = 0x0008_0000;
const PROC_THREAD_ATTRIBUTE_PARENT_PROCESS: usize = 0x0002_0000;
const INFINITE: DWORD = 0xFFFF_FFFF;
const WAIT_OBJECT_0: DWORD = 0x0000_0000;
const WAIT_ABANDONED: DWORD = 0x0000_0080;
const WAIT_TIMEOUT: DWORD = 0x0000_0102;
const WM_CLOSE: UINT = 0x0010;
const MB_OK: UINT = 0x0000_0000;
const MB_ICONINFORMATION: UINT = 0x0000_0040;
const SEE_MASK_NOCLOSEPROCESS: DWORD = 0x0000_0040;
const SEE_MASK_NOASYNC: DWORD = 0x0000_0100;
const COINIT_APARTMENTTHREADED: DWORD = 0x2;
const COINIT_DISABLE_OLE1DDE: DWORD = 0x4;
const SW_SHOWNORMAL: i32 = 1;

#[repr(C)]
struct PROCESSENTRY32W {
    dwSize: DWORD,
    cntUsage: DWORD,
    th32ProcessID: DWORD,
    th32DefaultHeapID: usize,
    th32ModuleID: DWORD,
    cntThreads: DWORD,
    th32ParentProcessID: DWORD,
    pcPriClassBase: i32,
    dwFlags: DWORD,
    szExeFile: [u16; 260],
}

#[repr(C)]
struct SHELLEXECUTEINFOW {
    cbSize: DWORD,
    fMask: DWORD,
    hwnd: HWND,
    lpVerb: *const u16,
    lpFile: *const u16,
    lpParameters: *const u16,
    lpDirectory: *const u16,
    nShow: i32,
    hInstApp: HINSTANCE,
    lpIDList: *mut core::ffi::c_void,
    lpClass: *const u16,
    hkeyClass: HKEY,
    dwHotKey: DWORD,
    hIconOrMonitor: HANDLE,
    hProcess: HANDLE,
}

#[repr(C)]
struct STARTUPINFOW {
    cb: DWORD,
    lpReserved: *mut u16,
    lpDesktop: *mut u16,
    lpTitle: *mut u16,
    dwX: DWORD,
    dwY: DWORD,
    dwXSize: DWORD,
    dwYSize: DWORD,
    dwXCountChars: DWORD,
    dwYCountChars: DWORD,
    dwFillAttribute: DWORD,
    dwFlags: DWORD,
    wShowWindow: u16,
    cbReserved2: u16,
    lpReserved2: *mut u8,
    hStdInput: HANDLE,
    hStdOutput: HANDLE,
    hStdError: HANDLE,
}

#[repr(C)]
struct STARTUPINFOEXW {
    StartupInfo: STARTUPINFOW,
    lpAttributeList: *mut core::ffi::c_void,
}

#[repr(C)]
struct PROCESS_INFORMATION {
    hProcess: HANDLE,
    hThread: HANDLE,
    dwProcessId: DWORD,
    dwThreadId: DWORD,
}

#[repr(C)]
struct FILETIME {
    dwLowDateTime: DWORD,
    dwHighDateTime: DWORD,
}

#[repr(C)]
struct SYSTEMTIME {
    wYear: u16,
    wMonth: u16,
    wDayOfWeek: u16,
    wDay: u16,
    wHour: u16,
    wMinute: u16,
    wSecond: u16,
    wMilliseconds: u16,
}

type WNDENUMPROC = unsafe extern "system" fn(HWND, LPARAM) -> BOOL;

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(dwFlags: DWORD, th32ProcessID: DWORD) -> HANDLE;
    fn Process32FirstW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn Process32NextW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn OpenProcess(dwDesiredAccess: DWORD, bInheritHandle: BOOL, dwProcessId: DWORD) -> HANDLE;
    fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: DWORD) -> DWORD;
    fn TerminateProcess(hProcess: HANDLE, uExitCode: UINT) -> BOOL;
    fn GetProcessId(Process: HANDLE) -> DWORD;
    fn GetProcessTimes(
        hProcess: HANDLE,
        lpCreationTime: *mut FILETIME,
        lpExitTime: *mut FILETIME,
        lpKernelTime: *mut FILETIME,
        lpUserTime: *mut FILETIME,
    ) -> BOOL;
    fn QueryFullProcessImageNameW(
        hProcess: HANDLE,
        dwFlags: DWORD,
        lpExeName: *mut u16,
        lpdwSize: *mut DWORD,
    ) -> BOOL;
    fn CreateMutexW(
        lpMutexAttributes: *mut core::ffi::c_void,
        bInitialOwner: BOOL,
        lpName: *const u16,
    ) -> HANDLE;
    fn ReleaseMutex(hMutex: HANDLE) -> BOOL;
    fn GetLastError() -> DWORD;
    fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
    fn CloseHandle(hObject: HANDLE) -> BOOL;
    fn InitializeProcThreadAttributeList(
        lpAttributeList: *mut core::ffi::c_void,
        dwAttributeCount: DWORD,
        dwFlags: DWORD,
        lpSize: *mut usize,
    ) -> BOOL;
    fn UpdateProcThreadAttribute(
        lpAttributeList: *mut core::ffi::c_void,
        dwFlags: DWORD,
        Attribute: usize,
        lpValue: *mut core::ffi::c_void,
        cbSize: usize,
        lpPreviousValue: *mut core::ffi::c_void,
        lpReturnSize: *mut usize,
    ) -> BOOL;
    fn DeleteProcThreadAttributeList(lpAttributeList: *mut core::ffi::c_void);
    fn CreateProcessW(
        lpApplicationName: *const u16,
        lpCommandLine: *mut u16,
        lpProcessAttributes: *mut core::ffi::c_void,
        lpThreadAttributes: *mut core::ffi::c_void,
        bInheritHandles: BOOL,
        dwCreationFlags: DWORD,
        lpEnvironment: *mut core::ffi::c_void,
        lpCurrentDirectory: *const u16,
        lpStartupInfo: *mut STARTUPINFOW,
        lpProcessInformation: *mut PROCESS_INFORMATION,
    ) -> BOOL;
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(lpEnumFunc: WNDENUMPROC, lParam: LPARAM) -> BOOL;
    fn GetWindowThreadProcessId(hWnd: HWND, lpdwProcessId: *mut DWORD) -> DWORD;
    fn GetShellWindow() -> HWND;
    fn IsWindowVisible(hWnd: HWND) -> BOOL;
    fn PostMessageW(hWnd: HWND, Msg: UINT, wParam: WPARAM, lParam: LPARAM) -> BOOL;
    fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: UINT) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteExW(pExecInfo: *mut SHELLEXECUTEINFOW) -> BOOL;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(pvReserved: *mut core::ffi::c_void, dwCoInit: DWORD) -> i32;
    fn CoUninitialize();
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn local_timestamp_string() -> String {
    unsafe {
        let mut st: SYSTEMTIME = zeroed();
        GetLocalTime(&mut st);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

pub fn show_info_message(title: &str, text: &str) {
    let w_title = to_wide_null(title);
    let w_text = to_wide_null(text);
    unsafe {
        MessageBoxW(
            null_mut(),
            w_text.as_ptr(),
            w_title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Owned handle to a Win32 process (from `CreateProcessW` or `ShellExecuteExW`).
/// Keeping `handle` open prevents Windows from recycling this PID while we hold it.
pub struct OwnedProcess {
    handle: HANDLE,
    pid: Option<u32>,
}

// Win32 process HANDLEs are process-wide kernel handles and safe to transfer across threads.
unsafe impl Send for OwnedProcess {}

impl OwnedProcess {
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Returns the exact 64-bit Win32 FILETIME creation timestamp of this process.
    pub fn creation_time(&self) -> Option<u64> {
        if !self.handle.is_null() {
            if let Some(t) = get_handle_creation_time(self.handle) {
                return Some(t);
            }
        }
        self.pid.and_then(get_process_creation_time)
    }

    /// Waits via kernel `WaitForSingleObject` (0% CPU) if a handle was returned.
    pub fn wait(&self) {
        if !self.handle.is_null() {
            unsafe {
                WaitForSingleObject(self.handle, INFINITE);
            }
        }
    }

    /// Returns `true` if the process has exited (or no handle was available).
    pub fn has_exited(&self) -> bool {
        if self.handle.is_null() {
            return true;
        }
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_OBJECT_0 }
    }

    /// Attempts to force-terminate the held process handle (or by PID if handle lacks terminate rights).
    pub fn terminate(&self) -> Result<(), u32> {
        if !self.handle.is_null() {
            unsafe {
                if TerminateProcess(self.handle, 0) != 0 {
                    return Ok(());
                }
            }
        }
        if let Some(pid) = self.pid {
            terminate_pid(pid)
        } else {
            Err(5)
        }
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = null_mut();
        }
    }
}

fn get_handle_creation_time(handle: HANDLE) -> Option<u64> {
    if handle.is_null() {
        return None;
    }
    unsafe {
        let mut creation: FILETIME = zeroed();
        let mut exit: FILETIME = zeroed();
        let mut kernel: FILETIME = zeroed();
        let mut user: FILETIME = zeroed();
        if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
            Some(((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64))
        } else {
            None
        }
    }
}

/// Returns the 64-bit Win32 FILETIME creation timestamp for `pid` (used with PID to uniquely
/// identify a process instance without PID-reuse ambiguity).
pub fn get_process_creation_time(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let result = get_handle_creation_time(h);
        CloseHandle(h);
        result
    }
}

/// Returns `true` ONLY if `pid` is still actively running (not an exited zombie handle)
/// AND its 64-bit FILETIME creation timestamp matches `expected_created`.
pub fn is_pid_running_with_creation_time(pid: u32, expected_created: u64) -> bool {
    if pid == 0 || expected_created == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
            let ct = if alive {
                get_handle_creation_time(h)
            } else {
                None
            };
            CloseHandle(h);
            return alive && ct == Some(expected_created);
        }
    }
    // Fallback when SYNCHRONIZE is denied (e.g., elevated process)
    get_process_creation_time(pid) == Some(expected_created) && is_pid_alive(pid)
}

/// Returns `true` if any currently running `.exe` (excluding `exclude_pids`, `exclude_exes_lower`,
/// and self) has an image path containing `folder_needle_lower` (e.g. `\warframe\`).
pub fn has_other_exe_in_folder(
    folder_needle_lower: &str,
    exclude_pids: &HashSet<u32>,
    exclude_exes_lower: &HashSet<String>,
) -> bool {
    if folder_needle_lower.is_empty() {
        return false;
    }
    let self_pid = std::process::id();
    for entry in snapshot_processes() {
        if entry.pid == self_pid || exclude_pids.contains(&entry.pid) {
            continue;
        }
        if !entry.exe_lower.ends_with(".exe") || exclude_exes_lower.contains(&entry.exe_lower) {
            continue;
        }
        if let Some(img) = get_process_image_path(entry.pid) {
            let norm = img.replace('/', "\\").to_ascii_lowercase();
            if norm.contains(folder_needle_lower) {
                return true;
            }
        }
    }
    false
}

/// Returns the full executable image path for `pid` via `QueryFullProcessImageNameW`.
pub fn get_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len: DWORD = buf.len() as DWORD;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok != 0 && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

/// RAII guard for a Windows named mutex to serialize concurrent `runner_state.json` updates.
pub struct NamedMutexGuard {
    handle: HANDLE,
    acquired: bool,
}

impl Drop for NamedMutexGuard {
    fn drop(&mut self) {
        unsafe {
            if self.acquired && !self.handle.is_null() {
                ReleaseMutex(self.handle);
            }
            if !self.handle.is_null() {
                CloseHandle(self.handle);
            }
        }
    }
}

pub fn lock_state_mutex() -> Option<NamedMutexGuard> {
    let w_name = to_wide_null("Local\\GameLaunchWithOther_StateMutex");
    unsafe {
        let h = CreateMutexW(null_mut(), 0, w_name.as_ptr());
        if h.is_null() {
            return None;
        }
        let wait_res = WaitForSingleObject(h, 5000);
        let acquired = wait_res == WAIT_OBJECT_0 || wait_res == WAIT_ABANDONED;
        Some(NamedMutexGuard {
            handle: h,
            acquired,
        })
    }
}

/// Returns true if an environment variable belongs to Steam's game session / overlay injection
/// and should NOT be inherited by companion apps.
pub fn is_steam_session_env_var(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "steamappid"
            | "steamgameid"
            | "steamoverlaygameid"
            | "steamclientlaunch"
            | "steamenv"
            | "steamtenfoot"
            | "enable_vk_layer_valve_steam_overlay"
    ) || lower.starts_with("steam_compat_")
        || lower.starts_with("steam_fossilize_")
}

/// Builds a sorted, double-null-terminated UTF-16 Windows environment block stripped of Steam
/// game-session variables so companion apps never misidentify themselves as the launched game.
fn build_clean_companion_env_block() -> Vec<u16> {
    let mut vars: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let ks = k.to_string_lossy().into_owned();
            if is_steam_session_env_var(&ks) {
                None
            } else {
                Some((ks, v.to_string_lossy().into_owned()))
            }
        })
        .collect();

    vars.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));

    let mut block: Vec<u16> = Vec::new();
    for (k, v) in vars {
        let entry = format!("{k}={v}");
        block.extend(OsStr::new(&entry).encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Finds the desktop shell `explorer.exe` PID for the current user session.
pub fn find_explorer_pid() -> Option<u32> {
    unsafe {
        let hwnd = GetShellWindow();
        if !hwnd.is_null() {
            let mut pid: DWORD = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 {
                return Some(pid);
            }
        }
    }
    find_processes_by_name("explorer.exe").into_iter().next()
}

/// Spawns an `.exe` with `explorer.exe` set as its parent via `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`.
/// This detaches companion apps from Steam's process tree / Job Object so Steam will never stay stuck
/// in "Running" state if a companion remains in the tray or has `closeOnExit=false`.
/// Still returns the owned `hProcess` handle so runner.exe can reliably track and close it.
pub fn spawn_detached_via_explorer(
    exe_path: &str,
    raw_args: &str,
    working_dir: &str,
) -> Result<OwnedProcess, String> {
    let explorer_pid = find_explorer_pid().ok_or_else(|| "explorer.exe not found".to_string())?;

    unsafe {
        let mut h_parent = OpenProcess(PROCESS_CREATE_PROCESS, 0, explorer_pid);
        if h_parent.is_null() {
            let err = GetLastError();
            return Err(format!("OpenProcess(explorer.exe, pid={explorer_pid}) failed (err={err})"));
        }

        let mut attr_size: usize = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
        if attr_size == 0 {
            let err = GetLastError();
            CloseHandle(h_parent);
            return Err(format!("InitializeProcThreadAttributeList size query failed (err={err})"));
        }

        // Allocate usize-aligned buffer for the proc thread attribute list
        let word_count = (attr_size + size_of::<usize>() - 1) / size_of::<usize>();
        let mut attr_buf: Vec<usize> = vec![0usize; word_count];
        let attr_ptr = attr_buf.as_mut_ptr() as *mut core::ffi::c_void;

        if InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size) == 0 {
            let err = GetLastError();
            CloseHandle(h_parent);
            return Err(format!("InitializeProcThreadAttributeList failed (err={err})"));
        }

        let update_ok = UpdateProcThreadAttribute(
            attr_ptr,
            0,
            PROC_THREAD_ATTRIBUTE_PARENT_PROCESS,
            &mut h_parent as *mut HANDLE as *mut core::ffi::c_void,
            size_of::<HANDLE>(),
            null_mut(),
            null_mut(),
        );
        if update_ok == 0 {
            let err = GetLastError();
            DeleteProcThreadAttributeList(attr_ptr);
            CloseHandle(h_parent);
            return Err(format!("UpdateProcThreadAttribute failed (err={err})"));
        }

        let cmdline_str = if raw_args.trim().is_empty() {
            format!("\"{exe_path}\"")
        } else {
            format!("\"{exe_path}\" {raw_args}")
        };
        let w_app = to_wide_null(exe_path);
        let mut w_cmd = to_wide_null(&cmdline_str);
        let w_dir = if working_dir.trim().is_empty() {
            None
        } else {
            Some(to_wide_null(working_dir))
        };

        let mut env_block = build_clean_companion_env_block();

        let mut si_ex: STARTUPINFOEXW = zeroed();
        si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as DWORD;
        si_ex.lpAttributeList = attr_ptr;

        let mut pi: PROCESS_INFORMATION = zeroed();
        let create_ok = CreateProcessW(
            w_app.as_ptr(),
            w_cmd.as_mut_ptr(),
            null_mut(),
            null_mut(),
            0, // Do NOT inherit handles from runner/Steam
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_mut_ptr() as *mut core::ffi::c_void,
            w_dir.as_ref().map_or(null(), |v| v.as_ptr()),
            &mut si_ex.StartupInfo as *mut STARTUPINFOW,
            &mut pi,
        );
        let create_err = if create_ok == 0 { GetLastError() } else { 0 };

        DeleteProcThreadAttributeList(attr_ptr);
        CloseHandle(h_parent);

        if create_ok == 0 {
            return Err(format!("CreateProcessW(detached) failed (err={create_err})"));
        }

        if !pi.hThread.is_null() {
            CloseHandle(pi.hThread);
        }

        Ok(OwnedProcess {
            handle: pi.hProcess,
            pid: if pi.dwProcessId != 0 {
                Some(pi.dwProcessId)
            } else {
                None
            },
        })
    }
}

/// Launches a program via `ShellExecuteExW` (supports UAC elevation, .lnk, .bat, etc.)
/// and retains `hProcess` so the caller can wait on or track elevated processes cleanly.
pub fn shell_execute_process(
    file: &str,
    args: &str,
    working_dir: &str,
) -> Result<OwnedProcess, String> {
    let w_file = to_wide_null(file);
    let w_args = if args.trim().is_empty() {
        None
    } else {
        Some(to_wide_null(args))
    };
    let w_dir = if working_dir.trim().is_empty() {
        None
    } else {
        Some(to_wide_null(working_dir))
    };

    unsafe {
        // Per Win32 ShellExecuteExW docs: initialize STA COM + pass SEE_MASK_NOASYNC when called
        // from a short-lived worker thread so shell/DDE/UAC launches never get dropped on thread exit.
        let co_hr = CoInitializeEx(
            null_mut(),
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        );
        let need_co_uninit = co_hr >= 0;

        let mut info: SHELLEXECUTEINFOW = zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as DWORD;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = null();
        info.lpFile = w_file.as_ptr();
        info.lpParameters = w_args.as_ref().map_or(null(), |v| v.as_ptr());
        info.lpDirectory = w_dir.as_ref().map_or(null(), |v| v.as_ptr());
        info.nShow = SW_SHOWNORMAL;

        let ok = ShellExecuteExW(&mut info);
        let err = if ok == 0 { GetLastError() } else { 0 };
        if need_co_uninit {
            CoUninitialize();
        }

        if ok == 0 {
            return Err(format!("ShellExecuteExW failed for '{file}' (err={err})"));
        }

        let pid = if !info.hProcess.is_null() {
            let p = GetProcessId(info.hProcess);
            if p != 0 {
                Some(p)
            } else {
                None
            }
        } else {
            None
        };

        Ok(OwnedProcess {
            handle: info.hProcess,
            pid,
        })
    }
}

struct SnapshotEntry {
    pid: u32,
    parent_pid: u32,
    exe_lower: String,
}

fn snapshot_processes() -> Vec<SnapshotEntry> {
    let mut entries = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return entries;
        }

        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as DWORD;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_lower = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                entries.push(SnapshotEntry {
                    pid: entry.th32ProcessID,
                    parent_pid: entry.th32ParentProcessID,
                    exe_lower,
                });
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    entries
}

/// Returns all PIDs currently running whose executable filename matches `exe_name` (case-insensitive).
pub fn find_processes_by_name(exe_name: &str) -> Vec<u32> {
    let target_lower = exe_name.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return Vec::new();
    }
    snapshot_processes()
        .into_iter()
        .filter(|e| e.exe_lower == target_lower)
        .map(|e| e.pid)
        .collect()
}

/// Returns PIDs matching `exe_name` (case-insensitive) that are descendants of `root_pid`
/// via `th32ParentProcessID`. Helps avoid closing unrelated user-opened instances of multi-process apps.
pub fn find_descendants_by_name(root_pid: u32, exe_name: &str) -> Vec<u32> {
    let target_lower = exe_name.trim().to_ascii_lowercase();
    if root_pid == 0 || target_lower.is_empty() {
        return Vec::new();
    }

    let entries = snapshot_processes();
    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut exe_by_pid: HashMap<u32, String> = HashMap::new();

    for e in entries {
        children_by_parent.entry(e.parent_pid).or_default().push(e.pid);
        exe_by_pid.insert(e.pid, e.exe_lower);
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    let mut matched = Vec::new();

    visited.insert(root_pid);
    queue.push_back(root_pid);

    while let Some(curr) = queue.pop_front() {
        if let Some(children) = children_by_parent.get(&curr) {
            for &child_pid in children {
                if visited.insert(child_pid) {
                    if exe_by_pid.get(&child_pid).map(String::as_str) == Some(target_lower.as_str())
                    {
                        matched.push(child_pid);
                    }
                    queue.push_back(child_pid);
                }
            }
        }
    }

    matched
}

pub fn is_pid_alive(pid: u32) -> bool {
    snapshot_processes().into_iter().any(|e| e.pid == pid)
}

/// Force-terminates `pid` via `OpenProcess(PROCESS_TERMINATE)` + `TerminateProcess`.
/// Returns `Ok(())` on success or `Err(win32_error_code)` on failure (e.g., 5 = access denied).
pub fn terminate_pid(pid: u32) -> Result<(), u32> {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return Err(GetLastError());
        }
        let ok = TerminateProcess(h, 0);
        let err = if ok == 0 { GetLastError() } else { 0 };
        CloseHandle(h);
        if ok != 0 {
            Ok(())
        } else {
            Err(err)
        }
    }
}

/// Waits for `pid` to exit using kernel `WaitForSingleObject` (0% CPU).
/// Returns `true` if successfully waited via handle, `false` if `OpenProcess(SYNCHRONIZE)` was denied.
pub fn wait_for_pid_kernel(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let res = WaitForSingleObject(handle, INFINITE);
        CloseHandle(handle);
        res == WAIT_OBJECT_0
    }
}

/// Waits until all processes with `exe_name` matching `predicate` exit.
/// Uses kernel `WaitForSingleObject` whenever possible (0% CPU), falling back to lightweight polling
/// if anti-cheat denies `OpenProcess(SYNCHRONIZE)`.
pub fn wait_for_process_name_exit_matching<F>(exe_name: &str, predicate: F)
where
    F: Fn(u32) -> bool,
{
    loop {
        let pids: Vec<u32> = find_processes_by_name(exe_name)
            .into_iter()
            .filter(|&pid| predicate(pid))
            .collect();
        if pids.is_empty() {
            // Double-check in case the game briefly restarted itself (e.g., splash/handoff)
            thread::sleep(Duration::from_millis(2500));
            let still_any = find_processes_by_name(exe_name)
                .into_iter()
                .any(|pid| predicate(pid));
            if !still_any {
                return;
            }
            continue;
        }

        let mut waited_via_kernel = false;
        for pid in pids {
            if wait_for_pid_kernel(pid) {
                waited_via_kernel = true;
            }
        }

        if !waited_via_kernel {
            // Anti-cheat blocked OpenProcess(SYNCHRONIZE); fall back to 2-second polling (~0.01% CPU).
            thread::sleep(Duration::from_secs(2));
        }
    }
}

struct EnumWindowsCollectCtx {
    target_pids: HashSet<u32>,
    visible: HashMap<u32, Vec<HWND>>,
    hidden: HashMap<u32, Vec<HWND>>,
}

unsafe extern "system" fn enum_windows_collect_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumWindowsCollectCtx);
    let mut pid: DWORD = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if ctx.target_pids.contains(&pid) {
        if IsWindowVisible(hwnd) != 0 {
            ctx.visible.entry(pid).or_default().push(hwnd);
        } else {
            ctx.hidden.entry(pid).or_default().push(hwnd);
        }
    }
    1
}

/// Sends `WM_CLOSE` to visible top-level windows of each PID in `all_pids`.
/// Only falls back to hidden top-level windows when a PID has NO visible windows AND is in
/// `allow_hidden_fallback_pids` (`forceTerminate=true`), preventing tray/hotkey internal windows
/// from being broken on apps that have `forceTerminate=false`.
pub fn post_wm_close(all_pids: &HashSet<u32>, allow_hidden_fallback_pids: &HashSet<u32>) {
    if all_pids.is_empty() {
        return;
    }

    let mut ctx = EnumWindowsCollectCtx {
        target_pids: all_pids.clone(),
        visible: HashMap::new(),
        hidden: HashMap::new(),
    };

    unsafe {
        EnumWindows(
            enum_windows_collect_cb,
            &mut ctx as *mut EnumWindowsCollectCtx as LPARAM,
        );

        for &pid in all_pids {
            if let Some(vis_hwnds) = ctx.visible.get(&pid) {
                if !vis_hwnds.is_empty() {
                    for &hwnd in vis_hwnds {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    continue;
                }
            }
            if allow_hidden_fallback_pids.contains(&pid) {
                if let Some(hid_hwnds) = ctx.hidden.get(&pid) {
                    for &hwnd in hid_hwnds {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                }
            }
        }
    }
}
