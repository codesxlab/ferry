//! Small Windows helpers: the registry (browser hosts), suspending or shutting down the computer, and waiting for an
//! earlier instance to end before a restart takes over its place.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, LUID, WAIT_FAILED};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Shutdown::{
    EWX_FORCEIFHUNG, EWX_POWEROFF, ExitWindowsEx, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_APPLICATION,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// Prints to the console Ferry was started from (cmd, PowerShell): a window program has none of its own.
pub fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: plain call; without a parent console it fails and output goes nowhere, as before.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// A string as Windows wants it: UTF-16, ending in a zero.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

/// Sets the default value of `HKEY_CURRENT_USER\<subkey>`, creating the key.
pub fn set_registry_default(subkey: &str, value: &str) -> io::Result<()> {
    let data = wide(value);
    // SAFETY: both strings end in a zero; the size counts the zero, in bytes.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(subkey).as_ptr(),
            null(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    })
}

/// The default value of `HKEY_CURRENT_USER\<subkey>`, when the key has one.
pub fn registry_default(subkey: &str) -> Option<String> {
    let key = wide(subkey);
    let mut size = 0u32;
    // SAFETY: first call asks for the size only.
    let code = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), null(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size)
    };
    if code != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; size as usize / 2];
    // SAFETY: `buf` holds `size` bytes.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            null(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Removes `HKEY_CURRENT_USER\<subkey>` and everything under it; a missing key is fine.
pub fn delete_registry_key(subkey: &str) -> io::Result<()> {
    // SAFETY: the string ends in a zero.
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(subkey).as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

/// Suspending and shutting down need the shutdown privilege switched on in our own token (users have it, off).
fn enable_shutdown_privilege() -> io::Result<()> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle of our own process needs no closing; the token handle is closed below.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let found = LookupPrivilegeValueW(null(), SE_SHUTDOWN_NAME, &mut luid) != 0;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
        };
        let adjusted = found && AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut()) != 0;
        let error = io::Error::last_os_error();
        CloseHandle(token);
        // AdjustTokenPrivileges succeeds without the privilege too; its last error says whether it was assigned.
        if !adjusted || error.raw_os_error() != Some(0) {
            return Err(error);
        }
    }
    Ok(())
}

/// Puts the computer to sleep.
pub fn suspend() -> io::Result<()> {
    enable_shutdown_privilege()?;
    // SAFETY: plain call; sleep, not hibernate, wake-up events allowed.
    if unsafe { SetSuspendState(false, false, false) } { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Shuts the computer down; programs that hang are closed.
pub fn power_off() -> io::Result<()> {
    enable_shutdown_privilege()?;
    let reason = SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: plain call.
    if unsafe { ExitWindowsEx(EWX_POWEROFF | EWX_FORCEIFHUNG, reason) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Waits up to `timeout_ms` for process `pid` to end (a restart waits for the instance it replaces).
pub fn wait_for_process(pid: u32, timeout_ms: u32) {
    // SAFETY: the handle is closed after the wait; a process that is gone already gives no handle.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return;
        }
        if WaitForSingleObject(process, timeout_ms) == WAIT_FAILED {
            // Nothing else to do: start anyway.
        }
        CloseHandle(process);
    }
}
