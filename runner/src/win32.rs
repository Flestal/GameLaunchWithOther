#![allow(non_snake_case, non_camel_case_types, dead_code)]

use std::collections::{HashMap, HashSet};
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
const INFINITE: DWORD = 0xFFFF_FFFF;
const WAIT_OBJECT_0: DWORD = 0x0000_0000;
const WM_CLOSE: UINT = 0x0010;
const MB_OK: UINT = 0x0000_0000;
const MB_ICONINFORMATION: UINT = 0x0000_0040;
const SEE_MASK_NOCLOSEPROCESS: DWORD = 0x0000_0040;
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

type WNDENUMPROC = unsafe extern "system" fn(HWND, LPARAM) -> BOOL;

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

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(dwFlags: DWORD, th32ProcessID: DWORD) -> HANDLE;
    fn Process32FirstW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn Process32NextW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn OpenProcess(dwDesiredAccess: DWORD, bInheritHandle: BOOL, dwProcessId: DWORD) -> HANDLE;
    fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: DWORD) -> DWORD;
    fn TerminateProcess(hProcess: HANDLE, uExitCode: UINT) -> BOOL;
    fn GetProcessId(Process: HANDLE) -> DWORD;
    fn GetLastError() -> DWORD;
    fn GetLocalTime(lpSystemTime: *mut SYSTEMTIME);
    fn CloseHandle(hObject: HANDLE) -> BOOL;
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(lpEnumFunc: WNDENUMPROC, lParam: LPARAM) -> BOOL;
    fn GetWindowThreadProcessId(hWnd: HWND, lpdwProcessId: *mut DWORD) -> DWORD;
    fn IsWindowVisible(hWnd: HWND) -> BOOL;
    fn PostMessageW(hWnd: HWND, Msg: UINT, wParam: WPARAM, lParam: LPARAM) -> BOOL;
    fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: UINT) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteExW(pExecInfo: *mut SHELLEXECUTEINFOW) -> BOOL;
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

/// Owned handle to a process spawned via `ShellExecuteExW` (supports UAC elevation).
/// Keeping `handle` open prevents Windows from recycling this PID while we hold it.
pub struct ShellProcess {
    handle: HANDLE,
    pid: Option<u32>,
}

impl ShellProcess {
    pub fn pid(&self) -> Option<u32> {
        self.pid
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

impl Drop for ShellProcess {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = null_mut();
        }
    }
}

/// Launches a program via `ShellExecuteExW` (supports UAC elevation, .lnk, .bat, etc.)
/// and retains `hProcess` so the caller can wait on or track elevated processes cleanly.
pub fn shell_execute_process(
    file: &str,
    args: &str,
    working_dir: &str,
) -> Result<ShellProcess, String> {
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
        let mut info: SHELLEXECUTEINFOW = zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as DWORD;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = null();
        info.lpFile = w_file.as_ptr();
        info.lpParameters = w_args.as_ref().map_or(null(), |v| v.as_ptr());
        info.lpDirectory = w_dir.as_ref().map_or(null(), |v| v.as_ptr());
        info.nShow = SW_SHOWNORMAL;

        if ShellExecuteExW(&mut info) == 0 {
            let err = GetLastError();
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

        Ok(ShellProcess {
            handle: info.hProcess,
            pid,
        })
    }
}

/// Returns all PIDs currently running whose executable filename matches `exe_name` (case-insensitive).
pub fn find_processes_by_name(exe_name: &str) -> Vec<u32> {
    let target_lower = exe_name.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return Vec::new();
    }

    let mut pids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return pids;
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
                let current = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if current.to_ascii_lowercase() == target_lower {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    pids
}

pub fn is_pid_alive(pid: u32) -> bool {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as DWORD;
        let mut alive = false;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32ProcessID == pid {
                    alive = true;
                    break;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        alive
    }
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

/// Waits until all processes with `exe_name` exit.
/// Uses kernel `WaitForSingleObject` whenever possible (0% CPU), falling back to lightweight polling
/// if anti-cheat denies `OpenProcess(SYNCHRONIZE)`.
pub fn wait_for_process_name_exit(exe_name: &str) {
    loop {
        let pids = find_processes_by_name(exe_name);
        if pids.is_empty() {
            // Double-check in case the game briefly restarted itself (e.g., splash/handoff)
            thread::sleep(Duration::from_millis(2500));
            if find_processes_by_name(exe_name).is_empty() {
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

/// Sends `WM_CLOSE` to visible top-level windows of each PID first.
/// Only falls back to hidden top-level windows if a PID has NO visible windows at all.
pub fn post_wm_close_visible_first(pids: &HashSet<u32>) {
    if pids.is_empty() {
        return;
    }

    let mut ctx = EnumWindowsCollectCtx {
        target_pids: pids.clone(),
        visible: HashMap::new(),
        hidden: HashMap::new(),
    };

    unsafe {
        EnumWindows(
            enum_windows_collect_cb,
            &mut ctx as *mut EnumWindowsCollectCtx as LPARAM,
        );

        for &pid in pids {
            if let Some(vis_hwnds) = ctx.visible.get(&pid) {
                if !vis_hwnds.is_empty() {
                    for &hwnd in vis_hwnds {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    continue;
                }
            }
            if let Some(hid_hwnds) = ctx.hidden.get(&pid) {
                for &hwnd in hid_hwnds {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
        }
    }
}
