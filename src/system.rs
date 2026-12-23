//! The Windows calls: elevation, DNS cache, console and message box.

use std::{
    ffi::{OsStr, OsString},
    io, mem,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};

use blitz_adblocker::Error;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    },
    System::{
        Console::{ATTACH_PARENT_PROCESS, AttachConsole},
        Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::{
            MB_ICONERROR, MessageBoxW, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SystemParametersInfoW,
        },
    },
};

pub fn hosts_path() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join(r"System32\drivers\etc\hosts")
}

/// Changes the block, asking for administrator rights only if they are needed.
/// Blocks until the UAC prompt is answered.
pub fn apply(hosts: &Path, on: bool) -> Result<(), Error> {
    match apply_here(hosts, on) {
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied => {
            Ok(apply_elevated(hosts, on)?)
        }
        result => result,
    }
}

/// Changes the block with the rights this process already has.
pub fn apply_here(hosts: &Path, on: bool) -> Result<(), Error> {
    blitz_adblocker::apply(hosts, on)?;
    flush_dns();
    Ok(())
}

fn apply_elevated(hosts: &Path, on: bool) -> io::Result<()> {
    let mut args = OsString::from(if on { "enable" } else { "disable" });
    args.push(" --elevated --hosts \"");
    args.push(std::path::absolute(hosts)?);
    args.push("\"");
    let (verb, exe, args) = (wide("runas"), wide(std::env::current_exe()?), wide(args));

    // SAFETY: SHELLEXECUTEINFOW is plain data and all-zero is a valid value. The
    // strings outlive the call, and the process handle is closed exactly once.
    let code = unsafe {
        let mut info: SHELLEXECUTEINFOW = mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = exe.as_ptr();
        info.lpParameters = args.as_ptr();
        info.nShow = SW_HIDE;
        if ShellExecuteExW(&mut info) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = u32::MAX;
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        code as i32
    };
    match code {
        0 => Ok(()),
        1.. => Err(io::Error::from_raw_os_error(code)),
        _ => Err(io::Error::other("The administrator step failed.")),
    }
}

/// Drops cached answers, so the change applies to lookups made from now on.
fn flush_dns() {
    #[link(name = "dnsapi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn DnsFlushResolverCache() -> i32;
    }
    // SAFETY: takes no arguments. Failing only means old answers expire on their own.
    unsafe { DnsFlushResolverCache() };
}

pub fn show_in_explorer(path: &Path) -> io::Result<()> {
    let mut arg = OsString::from("/select,\"");
    arg.push(path);
    arg.push("\"");
    Command::new("explorer.exe").raw_arg(arg).spawn().map(drop)
}

/// A windowed program starts without a console; borrow the one it was run from.
pub fn attach_console() {
    // SAFETY: no memory is involved. It fails harmlessly when there is no console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Paints the title bar and border in the window's own colors. Windows 10 ignores this.
pub fn blend_title_bar(window: HWND, background: [u8; 3], text: [u8; 3]) {
    for (attribute, [r, g, b]) in [
        (DWMWA_CAPTION_COLOR, background),
        (DWMWA_BORDER_COLOR, background),
        (DWMWA_TEXT_COLOR, text),
    ] {
        let color = u32::from_le_bytes([r, g, b, 0]);
        // SAFETY: the pointer and size describe `color`, which outlives the call.
        unsafe { DwmSetWindowAttribute(window, attribute as u32, (&raw const color).cast(), 4) };
    }
}

/// The "Animation effects" switch in the Windows accessibility settings.
pub fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    // SAFETY: this query writes one BOOL, which `enabled` has room for.
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0);
    }
    enabled != 0
}

pub fn error_box(text: &str) {
    let (text, title) = (wide(text), wide("Blitz AdBlocker"));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
