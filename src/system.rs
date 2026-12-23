//! The Windows calls: elevation, DNS cache, console and message box.

use std::{
    ffi::{OsStr, OsString},
    io, mem,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};

use blitz_adblocker::{Error, List};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    },
    System::{
        Console::{ATTACH_PARENT_PROCESS, AttachConsole},
        Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::{
            MB_ICONERROR, MessageBoxW, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SystemParametersInfoW,
        },
    },
};

/// Exit code of the administrator copy when it cannot get the list.
pub const DOWNLOAD_FAILED: i32 = -2;

fn windows_dir() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    windows.into()
}

pub fn hosts_path() -> PathBuf {
    windows_dir().join(r"System32\drivers\etc\hosts")
}

const LIST_URL: &str =
    "https://raw.githubusercontent.com/starkayc/BlitzAdBlocker/master/domains.txt";

/// Downloads the current list with the curl that ships with Windows.
pub fn download_list() -> Result<List, Error> {
    let url = LIST_URL.to_owned();
    #[cfg(debug_assertions)] // for trying out list changes before they are pushed
    let url = std::env::var("BLITZ_LIST_URL").unwrap_or(url);
    let output = Command::new(windows_dir().join(r"System32\curl.exe"))
        .args(["--disable", "--fail", "--silent", "--max-time", "10"])
        .args(["--max-filesize", "1000000", &url])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    let list = str::from_utf8(&output.stdout).ok().and_then(List::parse);
    list.filter(|_| output.status.success())
        .ok_or(Error::Download)
}

/// Writes the block from `list`, or removes it without one. Asks for administrator
/// rights only if they are needed, and blocks until the UAC prompt is answered.
pub fn apply(hosts: &Path, list: Option<&List>) -> Result<(), Error> {
    match apply_here(hosts, list) {
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied => {
            apply_elevated(hosts, list)
        }
        result => result,
    }
}

/// Changes the block with the rights this process already has.
pub fn apply_here(hosts: &Path, list: Option<&List>) -> Result<(), Error> {
    blitz_adblocker::apply(hosts, list)?;
    flush_dns();
    Ok(())
}

fn apply_elevated(hosts: &Path, list: Option<&List>) -> Result<(), Error> {
    let mut args = OsString::from(if list.is_some() { "enable" } else { "disable" });
    // The administrator copy downloads the list itself. Handing it a file would let
    // any program on the PC change what gets blocked.
    if list.is_some_and(|list| *list != List::embedded()) {
        args.push(" --latest");
    }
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
            return Err(io::Error::last_os_error().into());
        }
        let mut code = u32::MAX;
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        code as i32
    };
    match code {
        0 => Ok(()),
        DOWNLOAD_FAILED => Err(Error::Download),
        1.. => Err(io::Error::from_raw_os_error(code).into()),
        _ => Err(io::Error::other("The administrator step failed.").into()),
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
