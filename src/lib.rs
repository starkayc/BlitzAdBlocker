//! Reading and editing the ad block section of a hosts file.

use std::{
    collections::HashSet,
    ffi::OsString,
    fmt, fs, io,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const BEGIN: &[u8] = b"# BEGIN BLITZADBLOCK";
const END: &[u8] = b"# END BLITZADBLOCK";
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The hosts to block, from `domains.txt`.
pub fn domains() -> impl Iterator<Item = &'static str> {
    include_str!("../domains.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

#[derive(Debug, PartialEq)]
pub enum State {
    Off,
    On {
        count: usize,
    },
    /// The section was written by another version with a different list.
    Outdated {
        missing: usize,
        extra: usize,
    },
}

#[derive(Debug)]
pub enum Error {
    /// The begin and end markers do not pair up, so it is unclear what to remove.
    Damaged,
    Utf16,
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Damaged => f.write_str(
                "The BLITZADBLOCK markers in the hosts file do not match up. \
                 Open the file, delete that section by hand, then try again.",
            ),
            Self::Utf16 => f.write_str(
                "The hosts file is saved as UTF-16. Save it as UTF-8 or ANSI, then try again.",
            ),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

/// Works on bytes, so text in any codepage outside the section is left untouched.
/// Returns the file without our section, and the hosts the section listed.
fn split(file: &[u8]) -> Result<(Vec<u8>, Option<HashSet<String>>), Error> {
    if file.starts_with(&[0xFF, 0xFE]) || file.starts_with(&[0xFE, 0xFF]) {
        return Err(Error::Utf16);
    }
    let mut rest = Vec::with_capacity(file.len());
    let mut listed = None;
    let mut inside = false;
    for line in file.split_inclusive(|&byte| byte == b'\n') {
        let text = line.strip_prefix(UTF8_BOM).unwrap_or(line).trim_ascii();
        if text == BEGIN {
            if inside {
                return Err(Error::Damaged);
            }
            inside = true;
            listed.get_or_insert_with(HashSet::new);
            // Keep a BOM that shares the line with the marker.
            rest.extend_from_slice(
                &line[..line.len() - line.strip_prefix(UTF8_BOM).unwrap_or(line).len()],
            );
        } else if text == END {
            if !inside {
                return Err(Error::Damaged);
            }
            inside = false;
        } else if inside {
            let text = String::from_utf8_lossy(text);
            if let (Some(hosts), Some(host)) = (&mut listed, text.strip_prefix("0.0.0.0 ")) {
                hosts.insert(host.trim().to_owned());
            }
        } else {
            rest.extend_from_slice(line);
        }
    }
    if inside {
        return Err(Error::Damaged);
    }
    Ok((rest, listed))
}

fn with_section(mut file: Vec<u8>) -> Vec<u8> {
    let crlf = file.is_empty() || file.windows(2).any(|pair| pair == b"\r\n");
    let eol: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    if !file.is_empty() && !file.ends_with(b"\n") {
        file.extend_from_slice(eol);
    }
    let mut push = |parts: &[&[u8]]| {
        for part in parts {
            file.extend_from_slice(part);
        }
        file.extend_from_slice(eol);
    };
    push(&[BEGIN]);
    for host in domains() {
        push(&[b"0.0.0.0 ", host.as_bytes()]);
    }
    push(&[END]);
    file
}

/// A missing hosts file is valid on Windows and means "no entries".
fn read(path: &Path) -> Result<Vec<u8>, Error> {
    match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => Ok(result?),
    }
}

/// The hosts our section blocks right now, or `None` without a section.
pub fn blocked(path: &Path) -> Result<Option<HashSet<String>>, Error> {
    Ok(split(&read(path)?)?.1)
}

pub fn state(path: &Path) -> Result<State, Error> {
    Ok(State::of(blocked(path)?.as_ref()))
}

impl State {
    /// Compares what `blocked` returned with the current list.
    pub fn of(blocked: Option<&HashSet<String>>) -> Self {
        let Some(blocked) = blocked else {
            return Self::Off;
        };
        let missing = domains().filter(|&host| !blocked.contains(host)).count();
        let extra = blocked.len() + missing - domains().count();
        if missing == 0 && extra == 0 {
            Self::On {
                count: blocked.len(),
            }
        } else {
            Self::Outdated { missing, extra }
        }
    }
}

/// Adds or refreshes the section (`on`), or removes it.
pub fn apply(path: &Path, on: bool) -> Result<(), Error> {
    let before = read(path)?;
    let (rest, listed) = split(&before)?;
    let after = if on { with_section(rest) } else { rest };
    if after == before {
        return Ok(());
    }
    // Only a file without our section is worth keeping as the backup.
    if on && listed.is_none() && path.exists() {
        fs::copy(path, sibling(path, ".blitzadblock.bak"))?;
    }
    let new = sibling(path, ".blitzadblock.new");
    let result = fs::write(&new, &after).and_then(|()| replace(path, &new));
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    Ok(result?)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Swaps `new` in for `path` in one step, so a crash cannot leave half a hosts file.
#[cfg(windows)]
fn replace(path: &Path, new: &Path) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    let Ok(metadata) = fs::metadata(path) else {
        return fs::rename(new, path);
    };
    // Some tools mark the hosts file read-only, which blocks the swap.
    let permissions = metadata.permissions();
    if permissions.readonly() {
        let mut writable = permissions.clone();
        #[allow(clippy::permissions_set_readonly_false)] // Unix-only concern
        writable.set_readonly(false);
        fs::set_permissions(path, writable)?;
    }
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<u16>>()
    };
    // Unlike a rename, ReplaceFileW keeps the ACL and attributes of the old file.
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let ok = unsafe {
        ReplaceFileW(
            wide(path).as_ptr(),
            wide(new).as_ptr(),
            null(),
            0,
            null(),
            null(),
        )
    };
    let result = if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    };
    if permissions.readonly() {
        fs::set_permissions(path, permissions)?;
    }
    result
}

#[cfg(not(windows))]
fn replace(path: &Path, new: &Path) -> io::Result<()> {
    fs::rename(new, path)
}
