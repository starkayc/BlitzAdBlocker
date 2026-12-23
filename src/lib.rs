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
/// Inside the section, before the date of the list it was written from.
const VERSION: &str = "# List: ";
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The hosts to block.
#[derive(Clone, Debug, PartialEq)]
pub struct List {
    /// The date it was updated, as `YYYY-MM-DD`, so later dates sort higher.
    pub version: String,
    pub hosts: Vec<String>,
}

impl List {
    /// The list this program was built with.
    pub fn embedded() -> Self {
        Self::parse(include_str!("../domains.txt")).expect("domains.txt is valid")
    }

    /// Reads the format of `domains.txt`. A download can be damaged or wrong, so
    /// one bad line rejects all of it.
    pub fn parse(text: &str) -> Option<Self> {
        let version = text
            .lines()
            .find_map(|line| line.strip_prefix("# Updated: "))?;
        let hosts: Vec<_> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect();
        let unique = hosts.iter().collect::<HashSet<_>>().len() == hosts.len();
        let valid = is_date(version.trim())
            && (1..=5000).contains(&hosts.len())
            && unique
            && hosts.iter().all(|host| is_blockable(host));
        valid.then(|| Self {
            version: version.trim().to_owned(),
            hosts,
        })
    }
}

fn is_date(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// A plain host name that does not belong to Blitz itself.
fn is_blockable(host: &str) -> bool {
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let own = ["blitz.gg", "blitzapp.gg", "iesdev.com"];
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(label)
        && !own.iter().any(|own| {
            host.strip_suffix(own)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

/// What our part of the hosts file holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// Empty in a section written before lists had dates.
    pub version: String,
    pub hosts: HashSet<String>,
}

#[derive(Debug, PartialEq)]
pub enum State {
    Off,
    On {
        count: usize,
    },
    /// The list has changes the section does not.
    Outdated {
        count: usize,
        missing: usize,
        extra: usize,
    },
}

#[derive(Debug)]
pub enum Error {
    /// The begin and end markers do not pair up, so it is unclear what to remove.
    Damaged,
    Utf16,
    Download,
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
            Self::Download => f.write_str(
                "The new blocklist could not be downloaded. Check your connection, then try again.",
            ),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

/// Works on bytes, so text in any codepage outside the section is left untouched.
/// Returns the file without our section, and the section.
fn split(file: &[u8]) -> Result<(Vec<u8>, Option<Section>), Error> {
    if file.starts_with(&[0xFF, 0xFE]) || file.starts_with(&[0xFE, 0xFF]) {
        return Err(Error::Utf16);
    }
    let mut rest = Vec::with_capacity(file.len());
    let mut section: Option<Section> = None;
    let mut inside = false;
    for line in file.split_inclusive(|&byte| byte == b'\n') {
        let text = line.strip_prefix(UTF8_BOM).unwrap_or(line).trim_ascii();
        if text == BEGIN {
            if inside {
                return Err(Error::Damaged);
            }
            inside = true;
            section.get_or_insert_default();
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
            if let Some(section) = &mut section {
                if let Some(host) = text.strip_prefix("0.0.0.0 ") {
                    section.hosts.insert(host.trim().to_owned());
                } else if let Some(version) = text.strip_prefix(VERSION) {
                    section.version = version.trim().to_owned();
                }
            }
        } else {
            rest.extend_from_slice(line);
        }
    }
    if inside {
        return Err(Error::Damaged);
    }
    Ok((rest, section))
}

fn with_section(mut file: Vec<u8>, list: &List) -> Vec<u8> {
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
    push(&[VERSION.as_bytes(), list.version.as_bytes()]);
    for host in &list.hosts {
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

/// Our section of the hosts file, or `None` without one.
pub fn section(path: &Path) -> Result<Option<Section>, Error> {
    Ok(split(&read(path)?)?.1)
}

impl State {
    pub fn of(section: Option<&Section>, list: &List) -> Self {
        let Some(section) = section else {
            return Self::Off;
        };
        let count = section.hosts.len();
        let missing = list
            .hosts
            .iter()
            .filter(|&host| !section.hosts.contains(host))
            .count();
        let extra = count + missing - list.hosts.len();
        // Offline, the embedded list can be older than what was downloaded before.
        if section.version > list.version || missing == 0 && extra == 0 {
            Self::On { count }
        } else {
            Self::Outdated {
                count,
                missing,
                extra,
            }
        }
    }
}

/// Writes the section from `list`, or removes it without one.
pub fn apply(path: &Path, list: Option<&List>) -> Result<(), Error> {
    let before = read(path)?;
    let (rest, section) = split(&before)?;
    let after = match (list, &section) {
        // Never go back to an older list.
        (Some(list), Some(section)) if section.version > list.version => return Ok(()),
        (Some(list), _) => with_section(rest, list),
        (None, _) => rest,
    };
    if after == before {
        return Ok(());
    }
    // Only a file without our section is worth keeping as the backup.
    if list.is_some() && section.is_none() && path.exists() {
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
