use std::{fs, path::PathBuf};

use crate::{Error, State, apply, domains, state};

const BEGIN: &str = "# BEGIN BLITZADBLOCK";
const END: &str = "# END BLITZADBLOCK";

/// A hosts file in its own temporary folder.
struct Hosts(PathBuf);

impl Hosts {
    fn new(name: &str, content: impl AsRef<[u8]>) -> Self {
        let dir =
            std::env::temp_dir().join(format!("blitz-adblocker-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("hosts"), content).unwrap();
        Self(dir)
    }
    fn path(&self) -> PathBuf {
        self.0.join("hosts")
    }
    fn read(&self) -> Vec<u8> {
        fs::read(self.path()).unwrap()
    }
    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_on(hosts: &Hosts) -> bool {
    state(&hosts.path()).unwrap()
        == State::On {
            count: domains().count(),
        }
}

#[test]
fn on_then_off_restores_the_exact_bytes() {
    let cases: [(&str, &[u8]); 5] = [
        ("crlf", b"# comment\r\n127.0.0.1 localhost\r\n"),
        ("lf", b"127.0.0.1 localhost\n"),
        ("mixed", b"1.1.1.1 a\r\n2.2.2.2 b\n\n\n"),
        // "caf\xE9" is Windows-1252 and not valid UTF-8.
        ("ansi", b"# caf\xE9\r\n10.0.0.1 nas\r\n"),
        ("bom", b"\xEF\xBB\xBF# utf-8\r\n"),
    ];
    for (name, content) in cases {
        let hosts = Hosts::new(name, content);
        apply(&hosts.path(), true).unwrap();
        assert!(is_on(&hosts), "{name}");
        assert!(hosts.read().starts_with(content), "{name}");
        apply(&hosts.path(), false).unwrap();
        assert_eq!(hosts.read(), content, "{name}");
        assert_eq!(state(&hosts.path()).unwrap(), State::Off, "{name}");
    }
}

#[test]
fn uses_the_line_endings_of_the_file() {
    let hosts = Hosts::new("eol", "127.0.0.1 localhost\n");
    apply(&hosts.path(), true).unwrap();
    assert!(!hosts.read().contains(&b'\r'));
}

#[test]
fn a_last_line_without_a_newline_is_not_joined_to_the_section() {
    let hosts = Hosts::new("no-newline", "127.0.0.1 localhost\r\n10.0.0.1 nas");
    apply(&hosts.path(), true).unwrap();
    assert!(is_on(&hosts));
    assert!(
        String::from_utf8(hosts.read())
            .unwrap()
            .contains(&format!("10.0.0.1 nas\r\n{BEGIN}\r\n"))
    );
}

#[test]
fn an_older_section_is_outdated_and_can_be_updated() {
    let old = format!(
        "127.0.0.1 localhost\r\n\r\n{BEGIN}\r\n0.0.0.0 aditude.io\r\n0.0.0.0 gone.example\r\n{END}\r\n9.9.9.9 after\r\n"
    );
    let hosts = Hosts::new("v1", old);
    let expected = State::Outdated {
        missing: domains().count() - 1,
        extra: 1,
    };
    assert_eq!(state(&hosts.path()).unwrap(), expected);

    apply(&hosts.path(), true).unwrap();
    assert!(is_on(&hosts));
    let text = String::from_utf8(hosts.read()).unwrap();
    assert!(text.contains("9.9.9.9 after") && !text.contains("gone.example"));
    assert_eq!(text.matches(BEGIN).count(), 1);
}

#[test]
fn the_backup_never_contains_the_section() {
    let hosts = Hosts::new("backup", "first\r\n");
    let backup = hosts.0.join("hosts.blitzadblock.bak");
    apply(&hosts.path(), true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"first\r\n");

    // Updating an outdated section must leave the backup alone.
    let text = String::from_utf8(hosts.read())
        .unwrap()
        .replace("0.0.0.0 aditude.io\r\n", "");
    fs::write(hosts.path(), text).unwrap();
    apply(&hosts.path(), true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"first\r\n");
    assert_eq!(
        hosts.files(),
        ["hosts", "hosts.blitzadblock.bak"],
        "no temporary files left"
    );
}

#[test]
fn mismatched_markers_are_refused_and_nothing_is_written() {
    let cases = [
        (
            "no-end",
            format!("a\r\n{BEGIN}\r\n0.0.0.0 x.example\r\n10.0.0.1 nas\r\n"),
        ),
        ("no-begin", format!("a\r\n{END}\r\n")),
        ("nested", format!("{BEGIN}\r\n{BEGIN}\r\n{END}\r\n")),
    ];
    for (name, content) in cases {
        let hosts = Hosts::new(name, &content);
        assert!(
            matches!(state(&hosts.path()), Err(Error::Damaged)),
            "{name}"
        );
        for on in [true, false] {
            assert!(
                matches!(apply(&hosts.path(), on), Err(Error::Damaged)),
                "{name}"
            );
        }
        assert_eq!(hosts.read(), content.as_bytes(), "{name}");
        assert_eq!(hosts.files(), ["hosts"], "{name}");
    }
}

#[test]
fn utf16_is_refused() {
    let hosts = Hosts::new("utf16", b"\xFF\xFEa\0");
    assert!(matches!(apply(&hosts.path(), true), Err(Error::Utf16)));
    assert_eq!(hosts.read(), b"\xFF\xFEa\0");
}

#[test]
fn a_missing_file_is_off_and_gets_created() {
    let hosts = Hosts::new("missing", "");
    fs::remove_file(hosts.path()).unwrap();
    assert_eq!(state(&hosts.path()).unwrap(), State::Off);
    apply(&hosts.path(), true).unwrap();
    assert!(is_on(&hosts));
}

#[test]
fn a_read_only_file_is_changed_and_stays_read_only() {
    let hosts = Hosts::new("readonly", "a\r\n");
    let set = |readonly| {
        let mut permissions = fs::metadata(hosts.path()).unwrap().permissions();
        permissions.set_readonly(readonly);
        fs::set_permissions(hosts.path(), permissions).unwrap();
    };
    set(true);
    let result = apply(&hosts.path(), true);
    let readonly = fs::metadata(hosts.path()).unwrap().permissions().readonly();
    set(false); // so the folder can be deleted
    result.unwrap();
    assert!(is_on(&hosts));
    #[cfg(windows)]
    assert!(readonly);
    #[cfg(not(windows))]
    let _ = readonly;
}

#[test]
fn the_list_is_valid() {
    let mut seen = std::collections::HashSet::new();
    for host in domains() {
        assert!(seen.insert(host), "{host} is listed twice");
        let valid = |label: &str| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        assert!(
            host.contains('.') && host.split('.').all(valid),
            "{host} is not a host name"
        );
        for own in ["blitz.gg", "blitzapp.gg", "iesdev.com"] {
            assert!(
                host != own && !host.ends_with(&format!(".{own}")),
                "{host} belongs to Blitz"
            );
        }
    }
    assert!(seen.len() > 100);
}
