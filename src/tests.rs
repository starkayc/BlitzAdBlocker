use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{Error, List, Section, State, section};

const BEGIN: &str = "# BEGIN BLITZADBLOCK";
const END: &str = "# END BLITZADBLOCK";

fn state(path: &Path) -> Result<State, Error> {
    Ok(State::of(section(path)?.as_ref(), &List::embedded()))
}

fn apply(path: &Path, on: bool) -> Result<(), Error> {
    crate::apply(path, on.then(List::embedded).as_ref())
}

fn count() -> usize {
    List::embedded().hosts.len()
}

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
    state(&hosts.path()).unwrap() == State::On { count: count() }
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
        count: 2,
        missing: count() - 1,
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

fn list(version: &str, hosts: &[&str]) -> List {
    let text = format!("# Updated: {version}\n{}\n", hosts.join("\n"));
    List::parse(&text).unwrap()
}

#[test]
fn a_newer_list_is_offered_and_never_replaced_by_an_older_one() {
    let hosts = Hosts::new("versions", "127.0.0.1 localhost\r\n");
    let old = list("2026-01-01", &["a.example"]);
    let new = list("2026-02-01", &["a.example", "b.example"]);
    let state = |list| State::of(section(&hosts.path()).unwrap().as_ref(), list);

    crate::apply(&hosts.path(), Some(&old)).unwrap();
    let outdated = State::Outdated {
        count: 1,
        missing: 1,
        extra: 0,
    };
    assert_eq!(state(&new), outdated);

    crate::apply(&hosts.path(), Some(&new)).unwrap();
    assert_eq!(state(&new), State::On { count: 2 });
    assert_eq!(state(&old), State::On { count: 2 });
    let before = hosts.read();
    crate::apply(&hosts.path(), Some(&old)).unwrap();
    assert_eq!(hosts.read(), before);
}

#[test]
fn a_new_date_alone_is_not_an_update() {
    let section = Section {
        version: "2026-01-01".into(),
        hosts: ["a.example".to_owned()].into(),
    };
    let same = list("2026-02-01", &["a.example"]);
    assert_eq!(State::of(Some(&section), &same), State::On { count: 1 });
}

#[test]
fn bad_downloads_are_rejected() {
    let parse = |hosts: &str| List::parse(&format!("# Updated: 2026-01-01\n{hosts}\n"));
    assert!(parse("a.example").is_some());
    for bad in [
        "",
        "<html>",
        "404: Not Found",
        "localhost",
        "1.2.3.4 bank.example",
        "a.example b.example",
        "UPPER.example",
        "a.example\na.example",
        "-a.example",
        "a..example",
        "blitz.gg",
        "utils.iesdev.com",
    ] {
        assert!(parse(bad).is_none(), "{bad}");
    }
    assert!(List::parse("a.example").is_none(), "no date");
    assert!(
        List::parse("# Updated: soon\na.example").is_none(),
        "bad date"
    );
    assert!(parse("notblitz.gg").is_some());
}

#[test]
fn the_embedded_list_is_valid() {
    assert!(count() > 100);
}
