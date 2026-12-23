#![windows_subsystem = "windows"]

#[cfg(not(windows))]
compile_error!("blitz-adblocker edits the Windows hosts file and only builds for Windows");

mod system;
mod ui;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use blitz_adblocker::{Error, List, State, section};

const USAGE: &str = "\
Usage: blitz-adblocker [COMMAND] [--hosts <FILE>]

Without a command, opens the window.

Commands:
  enable    Block the ad hosts, using the newest list if it can be downloaded
  disable   Remove the block
  status    Show the current state (exit code 0 on, 3 off, 4 out of date)

Options:
  --hosts <FILE>  Use this file instead of the Windows hosts file
  --version       Show the version
  --help          Show this help";

fn main() -> ExitCode {
    let mut command = None;
    let mut hosts = None;
    let mut elevated = false;
    let mut latest = false;
    let mut args = std::env::args_os().skip(1);
    let mut bad_usage = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--hosts") => match args.next() {
                Some(file) => hosts = Some(PathBuf::from(file)),
                None => bad_usage = true,
            },
            // Set on the copy we start as administrator, so it never starts another.
            Some("--elevated") => elevated = true,
            // Tells that copy to download the list instead of using its own.
            Some("--latest") => latest = true,
            Some(text) if command.is_none() => command = Some(text.to_owned()),
            _ => bad_usage = true,
        }
    }
    let hosts = hosts.unwrap_or_else(system::hosts_path);

    if command.is_none() && !bad_usage {
        return match ui::run(hosts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                system::error_box(&format!("The window could not be opened: {error}"));
                ExitCode::FAILURE
            }
        };
    }

    system::attach_console();
    let on = match command.as_deref() {
        _ if bad_usage => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        Some("enable") => true,
        Some("disable") => false,
        Some("status") => {
            return match state(&hosts, &List::embedded()) {
                Ok(state) => {
                    println!("{}", describe(&state));
                    ExitCode::from(match state {
                        State::On { .. } => 0,
                        State::Off => 3,
                        State::Outdated { .. } => 4,
                    })
                }
                Err(error) => fail(&error),
            };
        }
        Some("--version" | "-V") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    if elevated {
        // The parent turns this code back into a message.
        let list = match (on, latest) {
            (false, _) => Ok(None),
            (true, false) => Ok(Some(List::embedded())),
            (true, true) => system::download_list().map(Some),
        };
        let result = list.and_then(|list| system::apply_here(&hosts, list.as_ref()));
        std::process::exit(match result {
            Ok(()) => 0,
            Err(Error::Download) => system::DOWNLOAD_FAILED,
            Err(Error::Io(error)) => error.raw_os_error().unwrap_or(-1),
            Err(_) => -1,
        });
    }
    let list = if on { newest_list() } else { List::embedded() };
    let result = system::apply(&hosts, on.then_some(&list)).and_then(|()| state(&hosts, &list));
    match result {
        Ok(state) => {
            println!("{}", describe(&state));
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error),
    }
}

fn state(hosts: &Path, list: &List) -> Result<State, Error> {
    Ok(State::of(section(hosts)?.as_ref(), list))
}

/// The downloaded list, or our own when offline or when ours is newer.
fn newest_list() -> List {
    let own = List::embedded();
    match system::download_list() {
        Ok(list) if list.version >= own.version => list,
        _ => own,
    }
}

fn describe(state: &State) -> String {
    match state {
        State::Off => "off".into(),
        State::On { count } => format!("on, {count} hosts blocked"),
        State::Outdated { missing, extra, .. } => {
            format!("out of date, {missing} hosts to add and {extra} to remove")
        }
    }
}

fn fail(error: &Error) -> ExitCode {
    eprintln!("error: {error}");
    ExitCode::FAILURE
}
