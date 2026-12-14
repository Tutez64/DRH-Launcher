//! The modder commands (`--new-mod`, `--check-mod`, …): run without the UI,
//! print to the console, and exit with 0 on success.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use crate::mods::check::check_mod;
use crate::mods::index_ci::{build_index, check_entry};
use crate::mods::new::new_mod;
use crate::mods::pack::pack_mod;
use crate::mods::reach;
use crate::mods::run::run_mod;
use crate::mods::submit::submit_mod;

#[derive(Debug, Eq, PartialEq)]
pub enum Command {
    New(PathBuf),
    Check(PathBuf),
    /// The mod's folder, and where the zip and its entry go.
    Pack(PathBuf, PathBuf),
    /// The mod's folder or zip.
    Run(PathBuf),
    /// The mod's folder, the account holding the index fork when it is not
    /// the repository's owner, and whether to open the pages in the browser.
    Submit(PathBuf, Option<String>, bool),
    /// Index CI: an added entry, the index it joins, a work folder, and
    /// whether a reviewer accepted a takeover.
    CheckEntry(PathBuf, PathBuf, PathBuf, bool),
    /// Index CI: the index checkout, the file to write, and where to write
    /// the versions that no longer install.
    BuildIndex(PathBuf, PathBuf, Option<PathBuf>),
}

const USAGE: &str = "usage:
  DRH-Launcher --new-mod <dir>
  DRH-Launcher --check-mod <dir>
  DRH-Launcher --run-mod <dir or zip>
  DRH-Launcher --pack-mod <dir> [<out-dir>]
  DRH-Launcher --submit-mod <dir> [<fork-owner>] [--no-browser]
index CI:
  DRH-Launcher --check-entry <entry.json> <base-index-dir> <work-dir> [--takeover]
  DRH-Launcher --build-index <index-dir> <out-file> [<broken-file>]";

const NAMES: [&str; 7] = [
    "--new-mod",
    "--check-mod",
    "--run-mod",
    "--pack-mod",
    "--submit-mod",
    "--check-entry",
    "--build-index",
];

/// `None` when the arguments name no modder command: the launcher starts as
/// usual.
pub fn from_args(args: &[OsString]) -> Option<Result<Command, String>> {
    let name = args.first()?.to_str()?;
    let rest: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
    if !NAMES.contains(&name) {
        return None;
    }
    let command = match (name, rest.as_slice()) {
        ("--new-mod", [dir]) => Command::New(dir.clone()),
        ("--check-mod", [dir]) => Command::Check(dir.clone()),
        ("--pack-mod", [dir]) => Command::Pack(dir.clone(), PathBuf::from(".")),
        ("--pack-mod", [dir, out]) => Command::Pack(dir.clone(), out.clone()),
        ("--run-mod", [path]) => Command::Run(path.clone()),
        ("--submit-mod", rest) => {
            let (flags, operands): (Vec<_>, Vec<_>) = rest
                .iter()
                .partition(|arg| arg.as_os_str() == "--no-browser");
            match (operands.as_slice(), flags.len()) {
                ([dir], 0 | 1) => Command::Submit((*dir).clone(), None, flags.is_empty()),
                ([dir, owner], 0 | 1) => Command::Submit(
                    (*dir).clone(),
                    Some(owner.to_string_lossy().into_owned()),
                    flags.is_empty(),
                ),
                _ => return Some(Err(USAGE.to_string())),
            }
        }
        ("--check-entry", [entry, base, work]) => {
            Command::CheckEntry(entry.clone(), base.clone(), work.clone(), false)
        }
        ("--check-entry", [entry, base, work, flag]) if flag.as_os_str() == "--takeover" => {
            Command::CheckEntry(entry.clone(), base.clone(), work.clone(), true)
        }
        ("--build-index", [dir, out]) => Command::BuildIndex(dir.clone(), out.clone(), None),
        ("--build-index", [dir, out, broken]) => {
            Command::BuildIndex(dir.clone(), out.clone(), Some(broken.clone()))
        }
        _ => return Some(Err(USAGE.to_string())),
    };
    Some(Ok(command))
}

/// Runs the command named by the arguments, if any, and returns its exit
/// code.
pub fn run_if_requested(args: &[OsString]) -> Option<i32> {
    let command = from_args(args)?;
    attach_console();
    restore_working_directory();
    Some(match command {
        Ok(command) => match run(command) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        },
        Err(usage) => {
            eprintln!("{usage}");
            2
        }
    })
}

fn run(command: Command) -> Result<(), String> {
    match command {
        Command::New(dir) => new_mod(&dir, &mut std::io::stdin().lock()),
        Command::Check(dir) => match check_mod(&dir) {
            Ok(checked) => {
                let manifest = &checked.manifest;
                for note in checked
                    .notes
                    .iter()
                    .chain(&reach::notes(&checked.reach, None))
                {
                    println!("note: {note}");
                }
                println!("{} {}: ok", manifest.id, manifest.version);
                Ok(())
            }
            Err(problems) => {
                for problem in &problems {
                    println!("{problem}");
                }
                Err(format!(
                    "{} problem(s) in {}",
                    problems.len(),
                    dir.display()
                ))
            }
        },
        Command::Run(path) => run_mod(&path),
        Command::Pack(dir, out) => {
            let packed = pack_mod(&dir, &out)?;
            println!("{}", packed.zip.display());
            println!("{}", packed.entry.display());
            Ok(())
        }
        Command::Submit(dir, owner, open_browser) => {
            submit_mod(&dir, owner.as_deref(), open_browser)
        }
        Command::CheckEntry(entry, base, work, takeover) => {
            let report = check_entry(&entry, &base, &work, takeover);
            for note in &report.notes {
                println!("note: {note}");
            }
            for problem in &report.problems {
                println!("error: {problem}");
            }
            if report.problems.is_empty() {
                println!("{}: ok", entry.display());
                Ok(())
            } else {
                Err(format!(
                    "{} problem(s) in {}",
                    report.problems.len(),
                    entry.display()
                ))
            }
        }
        Command::BuildIndex(dir, out, broken) => {
            let built = build_index(&dir, &out)?;
            for note in &built.notes {
                println!("note: {note}");
            }
            if let Some(broken) = broken {
                let text = serde_json::to_string_pretty(&built.broken)
                    .map_err(|error| format!("Could not write {}: {error}", broken.display()))?;
                fs::write(&broken, format!("{text}\n"))
                    .map_err(|error| format!("Could not write {}: {error}", broken.display()))?;
            }
            println!("{}: {} entries", out.display(), built.entries);
            Ok(())
        }
    }
}

/// A release build is a GUI program on Windows: it has no console of its
/// own. Started from a console (through `bin\DRH-Launcher.cmd`), it writes to
/// that one.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType};
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    // Attaching points the three standard handles at the console, the ones
    // the shell redirected to a file or a pipe included: those are put back.
    unsafe {
        let handles = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|id| {
            let handle = GetStdHandle(id);
            let kind = GetFileType(handle);
            (id, handle, kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE)
        });
        AttachConsole(ATTACH_PARENT_PROCESS);
        for (id, handle, redirected) in handles {
            if redirected {
                SetStdHandle(id, handle);
            }
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

/// The AppImage's `AppRun` starts the launcher in its own `usr/` folder; the
/// paths a command names are relative to where it was run. The AppImage
/// runtime passes that folder as `OWD`, except with
/// `APPIMAGE_EXTRACT_AND_RUN` (as in CI): then the shell's `PWD` gives it.
fn restore_working_directory() {
    if std::env::var_os("APPIMAGE").is_none() {
        return;
    }
    if let Some(dir) = ["OWD", "PWD"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|dir| !dir.is_empty())
    {
        let _ = std::env::set_current_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_modder_commands() {
        assert_eq!(
            from_args(&args(&["--check-mod", "dir"])),
            Some(Ok(Command::Check(PathBuf::from("dir"))))
        );
        assert_eq!(
            from_args(&args(&["--pack-mod", "dir"])),
            Some(Ok(Command::Pack(PathBuf::from("dir"), PathBuf::from("."))))
        );
        assert_eq!(
            from_args(&args(&["--submit-mod", "dir", "me"])),
            Some(Ok(Command::Submit(
                PathBuf::from("dir"),
                Some("me".to_string()),
                true
            )))
        );
        for list in [
            ["--submit-mod", "dir", "--no-browser"].as_slice(),
            &["--submit-mod", "--no-browser", "dir"],
        ] {
            assert_eq!(
                from_args(&args(list)),
                Some(Ok(Command::Submit(PathBuf::from("dir"), None, false))),
                "{list:?}"
            );
        }
        assert_eq!(
            from_args(&args(&["--submit-mod", "dir", "me", "--no-browser"])),
            Some(Ok(Command::Submit(
                PathBuf::from("dir"),
                Some("me".to_string()),
                false
            )))
        );
        for list in [
            ["--submit-mod", "--no-browser"].as_slice(),
            &["--submit-mod", "dir", "--no-browser", "--no-browser"],
            &["--submit-mod", "dir", "me", "extra"],
        ] {
            assert!(matches!(from_args(&args(list)), Some(Err(_))), "{list:?}");
        }
        assert!(matches!(from_args(&args(&["--check-mod"])), Some(Err(_))));
        assert!(matches!(
            from_args(&args(&["--pack-mod", "a", "b", "c"])),
            Some(Err(_))
        ));
        assert_eq!(from_args(&args(&["--play"])), None);
        assert_eq!(from_args(&args(&[])), None);
    }
}
