use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use crate::config::LauncherConfig;
use crate::game_install::{game_executable_names, is_game_executable};
use crate::mods::library;
use crate::release_manifest::ManifestLaunchOptions;
use crate::{game_logs, paths, platform::Platform};

pub struct RunningGame {
    pub child: Child,
    pub session_log: game_logs::GameSessionLog,
    /// Started with the launcher's mods folder: `last-run.json` there is
    /// this session's.
    pub with_mods: bool,
    reaped_status: Option<ExitStatus>,
}

impl RunningGame {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn child_has_exited(&self) -> bool {
        self.reaped_status.is_some()
    }

    /// Wait for the tracked process and any remaining members of its launch tree.
    ///
    /// Pre-launch wrappers such as `prime-run` can exit as soon as they receive
    /// SIGTERM while the actual game is still running, so Stop must not treat
    /// the wrapper's exit as the end of the session.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if self.reaped_status.is_none() {
            self.reaped_status = self.child.try_wait()?;
        }
        match self.reaped_status {
            Some(status) if !launch_tree_is_alive(self.child.id()) => Ok(Some(status)),
            _ => Ok(None),
        }
    }

    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            if self.reaped_status.is_none() {
                self.reaped_status = Some(self.child.wait()?);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

#[cfg(unix)]
pub fn request_graceful_shutdown(child: &Child) -> Result<(), String> {
    signal_process_group(child, libc::SIGTERM, "SIGTERM")
}

#[cfg(unix)]
pub fn force_shutdown(child: &mut Child) -> Result<(), std::io::Error> {
    signal_process_group(child, libc::SIGKILL, "SIGKILL").map_err(std::io::Error::other)
}

#[cfg(unix)]
fn signal_process_group(
    child: &Child,
    signal: libc::c_int,
    signal_name: &str,
) -> Result<(), String> {
    let process_group = -(child.id() as libc::pid_t);
    let result = unsafe { libc::kill(process_group, signal) };
    if result == 0 {
        return Ok(());
    }

    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        // The group is already empty, which is the desired shutdown result.
        Ok(())
    } else {
        Err(format!(
            "Could not send {signal_name} to DRH process group: {error}"
        ))
    }
}

#[cfg(unix)]
fn launch_tree_is_alive(pgid: u32) -> bool {
    process_group_exists(pgid) && process_group_has_live_members(pgid)
}

#[cfg(not(unix))]
fn launch_tree_is_alive(_pgid: u32) -> bool {
    false
}

#[cfg(unix)]
fn process_group_exists(pgid: u32) -> bool {
    let result = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "linux")]
fn process_group_has_live_members(pgid: u32) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };

    entries.flatten().any(|entry| {
        if entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
            .is_none()
        {
            return false;
        }
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            return false;
        };
        matches!(
            parse_proc_stat_group_and_state(&stat),
            Some((process_pgid, state)) if process_pgid == pgid && state != 'Z'
        )
    })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_group_has_live_members(pgid: u32) -> bool {
    process_group_exists(pgid)
}

#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat_group_and_state(stat: &str) -> Option<(u32, char)> {
    let comm_end = stat.rfind(')')?;
    let mut fields = stat.get(comm_end + 1..)?.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let _ppid = fields.next()?;
    let pgid = fields.next()?.parse().ok()?;
    Some((pgid, state))
}

#[cfg(windows)]
pub fn request_graceful_shutdown(child: &Child) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    struct WindowSearch {
        process_id: u32,
        close_sent: bool,
    }

    unsafe extern "system" fn close_process_window(window: HWND, data: LPARAM) -> i32 {
        let search = unsafe { &mut *(data as *mut WindowSearch) };
        let mut process_id = 0;
        unsafe {
            GetWindowThreadProcessId(window, &mut process_id);
        }
        if process_id == search.process_id && unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0 {
            search.close_sent = true;
        }
        1
    }

    let mut search = WindowSearch {
        process_id: child.id(),
        close_sent: false,
    };
    unsafe {
        EnumWindows(
            Some(close_process_window),
            (&mut search as *mut WindowSearch) as LPARAM,
        );
    }

    if search.close_sent {
        Ok(())
    } else {
        Err("Could not find a DRH window to close.".to_string())
    }
}

#[cfg(windows)]
pub fn force_shutdown(child: &mut Child) -> Result<(), std::io::Error> {
    child.kill()
}

pub fn launch_game_with_options(
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
    installed_version: Option<&str>,
) -> Result<RunningGame, String> {
    let install_dir = config
        .install_dir
        .as_deref()
        .ok_or_else(|| "No install directory selected.".to_string())?;
    let game_dir = paths::game_dir(install_dir);
    let executable = find_game_executable(&game_dir)?;
    let launch_executable = resolve_launch_executable(&executable)?;

    let pre_launch = parse_pre_launch_command(&config.pre_launch_command)
        .map_err(|error| format!("Could not parse pre-launch command: {error}"))?;
    let game_args = game_args(config, launch_options, install_dir);
    let own_mods_dir = library::names_mods_dir(&config.effective_game_args(launch_options));
    if !own_mods_dir {
        library::clear_last_run(install_dir);
    }
    let with_mods = !own_mods_dir && library::names_mods_dir(&game_args);

    let mut command = if let Some((program, args)) = pre_launch.program.split_first() {
        let mut command = Command::new(program);
        command.args(args);
        command.arg(&launch_executable);
        command.args(&game_args);
        command
    } else {
        let mut command = Command::new(&launch_executable);
        command.args(&game_args);
        command
    };

    let command_summary = launch_command_summary_with_options(config, launch_options)?;
    let (log_file, session_log) = game_logs::create(
        install_dir,
        installed_version,
        Platform::current().id(),
        &command_summary,
    )?;
    let stderr_file = log_file.try_clone().map_err(|error| {
        let _ = game_logs::finish(
            &session_log,
            &format!("Could not prepare stderr capture: {error}"),
        );
        format!("Could not prepare game log: {error}")
    })?;

    command.current_dir(&game_dir);
    configure_game_process_environment(&mut command, &launch_executable);
    // After the launcher's own: what the player sets wins.
    command.envs(pre_launch.env.iter().map(|(name, value)| (name, value)));
    configure_game_process_group(&mut command);
    command.stdout(Stdio::from(log_file));
    command.stderr(Stdio::from(stderr_file));
    let child = command.spawn().map_err(|error| {
        let _ = game_logs::finish(&session_log, &format!("Launch failed: {error}"));
        match pre_launch.program.first() {
            // The game's own executable was found above: what is missing is the wrapper.
            Some(program) if error.kind() == std::io::ErrorKind::NotFound => format!(
                "Could not launch DRH. {}",
                pre_launch_program_not_found(program)
            ),
            _ => format!("Could not launch DRH: {error}"),
        }
    })?;

    Ok(RunningGame {
        child,
        session_log,
        with_mods,
        reaped_status: None,
    })
}

#[cfg(unix)]
fn configure_game_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // Pre-launch helpers such as prime-run may spawn the actual game as a child.
    // Giving each launch its own process group lets Stop target the whole launch tree.
    command.process_group(0);
}

#[cfg(not(unix))]
fn configure_game_process_group(_command: &mut Command) {}

fn configure_game_process_environment(command: &mut Command, launch_executable: &Path) {
    if !cfg!(target_os = "linux") {
        return;
    }

    clear_launcher_environment(command);

    let Some(window_class) = launch_executable.file_name() else {
        return;
    };
    command.env("SDL_VIDEO_WAYLAND_WMCLASS", window_class);
    command.env("SDL_VIDEO_X11_WMCLASS", window_class);
}

/// Keeps what describes DRHL itself out of a program it starts.
pub(crate) fn clear_launcher_environment(command: &mut Command) {
    if !cfg!(target_os = "linux") {
        return;
    }

    clear_parent_desktop_identity(command);
    clear_parent_appimage_environment(command, env::var_os("APPDIR").as_deref().map(Path::new));
}

fn clear_parent_desktop_identity(command: &mut Command) {
    // Do not let desktop environments associate DRH's window with DRHL's .desktop file.
    for name in [
        "BAMF_DESKTOP_FILE_HINT",
        "DESKTOP_STARTUP_ID",
        "GIO_LAUNCHED_DESKTOP_FILE",
        "GIO_LAUNCHED_DESKTOP_FILE_PID",
        "KSTARTUPID",
        "XDG_ACTIVATION_TOKEN",
    ] {
        command.env_remove(name);
    }
}

fn clear_parent_appimage_environment(command: &mut Command, appdir: Option<&Path>) {
    // AppImage runtime variables describe DRHL's mounted image, not the game process.
    for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        command.env_remove(name);
    }

    let Some(appdir) = appdir else {
        return;
    };
    remove_path_entries_under(command, "LD_LIBRARY_PATH", appdir);
    remove_path_entries_under(command, "PATH", appdir);
}

fn remove_path_entries_under(command: &mut Command, name: &str, parent: &Path) {
    let Some(value) = env::var_os(name) else {
        return;
    };
    match path_entries_without_parent(&value, parent) {
        Some(value) => command.env(name, value),
        None => command.env_remove(name),
    };
}

fn path_entries_without_parent(value: &OsStr, parent: &Path) -> Option<OsString> {
    let entries = env::split_paths(value)
        .filter(|entry| !entry.starts_with(parent))
        .collect::<Vec<_>>();
    if entries.is_empty() {
        None
    } else {
        env::join_paths(entries).ok()
    }
}

/// The configured arguments, then the launcher's `--mods-dir` unless they
/// name one.
fn game_args(
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
    install_dir: &Path,
) -> Vec<String> {
    let mut args = config.effective_game_args(launch_options);
    library::add_mods_dir(install_dir, &mut args);
    args
}

pub fn launch_command_summary_with_options(
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
) -> Result<String, String> {
    let install_dir = config
        .install_dir
        .as_deref()
        .ok_or_else(|| "No install directory selected.".to_string())?;
    let game_dir = paths::game_dir(install_dir);
    let executable = find_game_executable(&game_dir)?;
    let launch_executable = resolve_launch_executable(&executable)?;
    let pre_launch = parse_pre_launch_command(&config.pre_launch_command)
        .map_err(|error| format!("Could not parse pre-launch command: {error}"))?;
    let game_args = game_args(config, launch_options, install_dir);

    let assignments = pre_launch
        .env
        .iter()
        .map(|(name, value)| format!("{name}={}", quote_command_part(value)));
    let command = pre_launch
        .program
        .into_iter()
        .chain([launch_executable.display().to_string()])
        .chain(game_args)
        .map(|part| quote_command_part(&part));

    Ok(assignments.chain(command).collect::<Vec<_>>().join(" "))
}

/// A pre-launch command as Options holds it: environment variables for DRH,
/// written `NAME=value` first as in a shell, then the program that starts
/// DRH, if any, with its arguments.
#[derive(Debug, PartialEq, Eq)]
struct PreLaunchCommand {
    env: Vec<(String, String)>,
    program: Vec<String>,
}

/// How Home names the pre-launch command: its program's file name, or
/// without one, its first variable, a long value cut short. None when it is
/// empty, or does not parse, which Options says.
pub(crate) fn pre_launch_label(input: &str) -> Option<String> {
    let command = parse_pre_launch_command(input).ok()?;
    if let Some(program) = command.program.first() {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        return Some(name.to_string());
    }
    let (name, value) = command.env.first()?;
    let mut label = if value.chars().count() > 12 {
        format!("{name}=…")
    } else {
        format!("{name}={value}")
    };
    if command.env.len() > 1 {
        label.push_str(" …");
    }
    Some(label)
}

fn parse_pre_launch_command(input: &str) -> Result<PreLaunchCommand, String> {
    let mut words = parse_command_line(input)?.into_iter().peekable();
    let mut env = Vec::new();
    while let Some(assignment) = words.next_if(|word| env_assignment(word).is_some()) {
        let (name, value) = env_assignment(&assignment).expect("checked by next_if");
        env.push((name.to_string(), value.to_string()));
    }
    Ok(PreLaunchCommand {
        env,
        program: words.collect(),
    })
}

/// `NAME=value`, where the name is a shell's: a letter or `_`, then letters,
/// digits or `_`.
fn env_assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    let valid = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    valid.then_some((name, value))
}

/// Splits a command line typed in Options. Quotes, single or double, group
/// words. A backslash escapes the next character, except on Windows, where
/// it is a path separator: there, as Windows itself reads a command line,
/// only a run of backslashes followed by a quote escapes, halved, and an odd
/// run makes that quote a literal one.
pub fn parse_command_line(input: &str) -> Result<Vec<String>, String> {
    parse_command_line_for(input, cfg!(windows))
}

pub(crate) fn parse_command_line_for(input: &str, windows: bool) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut quote = None::<char>;

    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            ch if Some(ch) == quote => quote = None,
            '\\' if windows => {
                let mut run = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    run += 1;
                }
                if matches!(chars.peek(), Some('\'' | '"')) {
                    current.extend(std::iter::repeat_n('\\', run / 2));
                    if run % 2 == 1 {
                        current.extend(chars.next());
                    }
                } else {
                    current.extend(std::iter::repeat_n('\\', run));
                }
            }
            '\\' => {
                let Some(next) = chars.next() else {
                    current.push(ch);
                    continue;
                };
                current.push(next);
            }
            ch if ch.is_whitespace() && quote.is_none() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }

    if let Some(quote) = quote {
        return Err(format!("unterminated {quote} quote"));
    }

    if !current.is_empty() {
        args.push(current);
    }

    Ok(args)
}

/// Refuses a pre-launch command that cannot start: one that does not parse,
/// or whose program is neither a file nor found where launching looks for it.
pub fn check_pre_launch_command(input: &str) -> Result<(), String> {
    let command = parse_pre_launch_command(input)
        .map_err(|error| format!("Could not read the pre-launch command: {error}."))?;
    let Some(program) = command.program.first() else {
        return Ok(());
    };
    if find_program(program).is_some() {
        Ok(())
    } else {
        Err(pre_launch_program_not_found(program))
    }
}

fn pre_launch_program_not_found(program: &str) -> String {
    format!(
        "The pre-launch command's program `{program}` was not found. That command runs a program that starts DRH, such as prime-run, after the variables written `NAME=value` before it: remove the program in Options to start DRH directly."
    )
}

/// Where `Command::new(program)` would find `program`, as far as the launcher
/// can tell: an absolute path is taken as it is, a bare name is looked up in
/// `PATH` (and, on Windows, in the launcher's own folder), with `.exe` added
/// on Windows when it has no extension. A relative path depends on the
/// platform's rules for the game's working folder: it is let through.
fn find_program(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return program_file(path.to_path_buf());
    }
    if path.components().count() > 1 {
        return Some(path.to_path_buf());
    }

    let mut dirs = Vec::new();
    if cfg!(windows)
        && let Some(dir) = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    if let Some(value) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&value));
    }
    dirs.into_iter()
        .find_map(|dir| program_file(dir.join(program)))
}

fn program_file(path: PathBuf) -> Option<PathBuf> {
    let path = if cfg!(windows) && path.extension().is_none() {
        path.with_extension("exe")
    } else {
        path
    };
    path.is_file().then_some(path)
}

pub fn find_game_executable(game_dir: &Path) -> Result<PathBuf, String> {
    game_executable_names()
        .iter()
        .map(|name| game_dir.join(name))
        .find(|path| is_game_executable(path))
        .ok_or_else(|| {
            format!(
                "Could not find game executable. Tried: {}",
                game_executable_names().join(", ")
            )
        })
}

fn resolve_launch_executable(executable: &Path) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") || !executable.is_dir() {
        return Ok(executable.to_path_buf());
    }

    let macos_dir = executable.join("Contents").join("MacOS");
    let bundle_name = executable
        .file_stem()
        .and_then(|name| name.to_str())
        .map(|name| macos_dir.join(name));
    if let Some(bundle_executable) = bundle_name.filter(|path| path.is_file()) {
        ensure_executable_permission(&bundle_executable)?;
        return Ok(bundle_executable);
    }

    let bundle_executable = std::fs::read_dir(&macos_dir)
        .map_err(|error| format!("Could not inspect {}: {error}", macos_dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.is_file())
        .ok_or_else(|| format!("Could not find an executable in {}", macos_dir.display()))?;
    ensure_executable_permission(&bundle_executable)?;
    Ok(bundle_executable)
}

#[cfg(unix)]
fn ensure_executable_permission(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("Could not inspect {}: {error}", path.display()))?;
    let mode = metadata.permissions().mode();
    if mode & 0o100 != 0 {
        return Ok(());
    }

    let mut permissions = metadata.permissions();
    permissions.set_mode(mode | 0o100);
    std::fs::set_permissions(path, permissions)
        .map_err(|error| format!("Could not mark {} as executable: {error}", path.display()))
}

#[cfg(not(unix))]
fn ensure_executable_permission(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn quote_command_part(part: &str) -> String {
    if !part.is_empty()
        && part
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-' | '='))
    {
        return part.to_string();
    }

    format!("'{}'", part.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_pre_launch_command_by_its_program_or_first_variable() {
        assert_eq!(pre_launch_label("prime-run").as_deref(), Some("prime-run"));
        assert_eq!(
            pre_launch_label("/usr/bin/gamemoderun --flag").as_deref(),
            Some("gamemoderun")
        );
        assert_eq!(
            pre_launch_label("DRH_RENDER_THREADS=1 prime-run").as_deref(),
            Some("prime-run")
        );
        assert_eq!(
            pre_launch_label("DRH_RENDER_THREADS=1").as_deref(),
            Some("DRH_RENDER_THREADS=1")
        );
        assert_eq!(
            pre_launch_label("DRH_MODS_INTERPRETED=floor_sweep,party_board DRH_BLUR=0").as_deref(),
            Some("DRH_MODS_INTERPRETED=… …")
        );
        assert_eq!(pre_launch_label(""), None);
    }
    use crate::config::LaunchArgumentsMode;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn accepts_an_empty_pre_launch_command() {
        assert_eq!(check_pre_launch_command(""), Ok(()));
    }

    #[test]
    fn accepts_a_pre_launch_program_given_by_its_path() {
        let temp = tempdir().unwrap();
        let program = temp.path().join(if cfg!(windows) {
            "wrapper.exe"
        } else {
            "wrapper"
        });
        fs::write(&program, "").unwrap();
        let command = format!("\"{}\" --flag", temp.path().join("wrapper").display());

        assert_eq!(check_pre_launch_command(&command), Ok(()));
    }

    #[test]
    fn refuses_a_pre_launch_program_that_is_not_found() {
        let temp = tempdir().unwrap();
        let missing = format!("\"{}\"", temp.path().join("missing").display());

        for command in [
            "drhl-no-such-program dungeon loot manager",
            missing.as_str(),
        ] {
            let error = check_pre_launch_command(command).unwrap_err();
            assert!(error.contains("was not found"), "{error}");
        }
    }

    #[test]
    fn keeps_backslashes_of_windows_paths() {
        let args = parse_command_line_for(
            r#"C:\Tools\wrapper.exe "C:\Program Files\DRH" \\server\share"#,
            true,
        )
        .unwrap();

        assert_eq!(
            args,
            [
                r"C:\Tools\wrapper.exe",
                r"C:\Program Files\DRH",
                r"\\server\share"
            ]
        );
    }

    #[test]
    fn halves_backslashes_before_a_quote_on_windows() {
        let args = parse_command_line_for(r#"a\"b "c\\" d\\\"e 'f\'g'"#, true).unwrap();

        assert_eq!(args, [r#"a"b"#, r"c\", r#"d\"e"#, "f'g"]);
    }

    #[test]
    fn reads_backslash_as_an_escape_elsewhere_than_windows() {
        let args = parse_command_line_for(r#"a\ b "c\"d" e\\f"#, false).unwrap();

        assert_eq!(args, ["a b", r#"c"d"#, r"e\f"]);
    }

    #[test]
    fn reads_environment_variables_before_the_pre_launch_program() {
        let command =
            parse_pre_launch_command("DRH_RENDER_THREADS=1 _X2='a b' EMPTY= prime-run A=1")
                .unwrap();

        assert_eq!(
            command,
            PreLaunchCommand {
                env: vec![
                    ("DRH_RENDER_THREADS".to_string(), "1".to_string()),
                    ("_X2".to_string(), "a b".to_string()),
                    ("EMPTY".to_string(), String::new()),
                ],
                program: vec!["prime-run".to_string(), "A=1".to_string()],
            }
        );
    }

    #[test]
    fn reads_a_word_that_is_not_a_variable_name_as_the_program() {
        for word in ["=1", "2X=1", "A-B=1", "prime-run"] {
            let command = parse_pre_launch_command(word).unwrap();

            assert!(command.env.is_empty(), "{word}");
            assert_eq!(command.program, [word]);
        }
    }

    #[test]
    fn accepts_a_pre_launch_command_of_environment_variables_only() {
        assert_eq!(check_pre_launch_command("DRH_RENDER_THREADS=1"), Ok(()));
    }

    #[test]
    fn checks_the_program_after_the_environment_variables() {
        let error =
            check_pre_launch_command("DRH_RENDER_THREADS=1 drhl-no-such-program").unwrap_err();

        assert!(error.contains("`drhl-no-such-program`"), "{error}");
    }

    #[test]
    fn launch_command_summary_starts_with_the_environment_variables() {
        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        create_executable(&game_dir.join(game_executable_names()[0]));
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            pre_launch_command: "DRH_RENDER_THREADS=1 NAME='Player One' prime-run".to_string(),
            ..LauncherConfig::default()
        };

        let summary = launch_command_summary_with_options(&config, None).unwrap();

        assert!(
            summary.starts_with("DRH_RENDER_THREADS=1 NAME='Player One' prime-run "),
            "{summary}"
        );
    }

    #[test]
    fn refuses_a_pre_launch_command_that_does_not_parse() {
        let error = check_pre_launch_command("prime-run \"unclosed").unwrap_err();

        assert!(error.contains("unterminated"), "{error}");
    }

    #[test]
    fn finds_primary_game_executable() {
        let temp = tempdir().unwrap();
        create_executable(&temp.path().join(game_executable_names()[0]));

        let executable = find_game_executable(temp.path()).unwrap();

        assert_eq!(executable, temp.path().join(game_executable_names()[0]));
    }

    #[test]
    fn finds_legacy_game_executable() {
        let temp = tempdir().unwrap();
        create_executable(&temp.path().join(game_executable_names()[1]));

        let executable = find_game_executable(temp.path()).unwrap();

        assert_eq!(executable, temp.path().join(game_executable_names()[1]));
    }

    #[test]
    fn reports_missing_game_executable() {
        let temp = tempdir().unwrap();

        let error = find_game_executable(temp.path()).unwrap_err();

        assert!(error.contains("Could not find game executable"));
    }

    #[test]
    fn parses_command_line_with_quotes() {
        let args = parse_command_line("--name \"Dungeon Rampage\" --enabled true").unwrap();

        assert_eq!(args, vec!["--name", "Dungeon Rampage", "--enabled", "true"]);
    }

    #[test]
    fn rejects_unclosed_quotes() {
        let error = parse_command_line("--name \"Dungeon Rampage").unwrap_err();

        assert!(error.contains("unterminated"));
    }

    #[test]
    fn linux_launch_sets_game_desktop_identity() {
        let mut command = Command::new("DRH.exe");
        let launch_executable = Path::new("/games/Dungeon Rampage Haxe");

        configure_game_process_environment(&mut command, launch_executable);

        let removed = command
            .get_envs()
            .filter_map(|(name, value)| value.is_none().then_some(name))
            .collect::<Vec<_>>();
        let assigned = command
            .get_envs()
            .filter_map(|(name, value)| value.map(|value| (name, value)))
            .collect::<Vec<_>>();

        if cfg!(target_os = "linux") {
            assert!(removed.contains(&std::ffi::OsStr::new("APPIMAGE")));
            assert!(removed.contains(&std::ffi::OsStr::new("APPDIR")));
            assert!(removed.contains(&std::ffi::OsStr::new("ARGV0")));
            assert!(removed.contains(&std::ffi::OsStr::new("OWD")));
            assert!(removed.contains(&std::ffi::OsStr::new("DESKTOP_STARTUP_ID")));
            assert!(removed.contains(&std::ffi::OsStr::new("GIO_LAUNCHED_DESKTOP_FILE")));
            assert!(removed.contains(&std::ffi::OsStr::new("XDG_ACTIVATION_TOKEN")));
            assert!(assigned.contains(&(
                std::ffi::OsStr::new("SDL_VIDEO_WAYLAND_WMCLASS"),
                std::ffi::OsStr::new("Dungeon Rampage Haxe")
            )));
            assert!(assigned.contains(&(
                std::ffi::OsStr::new("SDL_VIDEO_X11_WMCLASS"),
                std::ffi::OsStr::new("Dungeon Rampage Haxe")
            )));
        } else {
            assert!(removed.is_empty());
            assert!(assigned.is_empty());
        }
    }

    #[test]
    fn removes_appimage_paths_from_path_like_environment_values() {
        let appdir = Path::new("/tmp/DRHL.AppDir");
        let value = std::env::join_paths([
            Path::new("/usr/bin"),
            Path::new("/tmp/DRHL.AppDir/usr/bin"),
            Path::new("/tmp/DRHL.AppDir/usr/lib"),
            Path::new("/opt/game/bin"),
        ])
        .unwrap();

        let filtered = path_entries_without_parent(&value, appdir).unwrap();
        let entries = std::env::split_paths(&filtered).collect::<Vec<_>>();

        assert_eq!(
            entries,
            vec![Path::new("/usr/bin"), Path::new("/opt/game/bin")]
        );
    }

    #[test]
    fn removes_empty_appimage_path_like_environment_values() {
        let appdir = Path::new("/tmp/DRHL.AppDir");
        let value = std::env::join_paths([
            Path::new("/tmp/DRHL.AppDir/usr/bin"),
            Path::new("/tmp/DRHL.AppDir/usr/lib"),
        ])
        .unwrap();

        assert!(path_entries_without_parent(&value, appdir).is_none());
    }

    #[test]
    #[cfg(unix)]
    fn repairs_missing_owner_execute_permission() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().unwrap();
        let executable = temp.path().join("Dungeon Rampage Haxe");
        fs::write(&executable, "").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();

        ensure_executable_permission(&executable).unwrap();

        let mode = fs::metadata(&executable).unwrap().permissions().mode();
        assert_ne!(mode & 0o100, 0);
    }

    #[test]
    fn launch_command_summary_uses_installed_executable_path() {
        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_executable_names()[0]);
        create_executable(&executable);
        let launch_executable = resolve_launch_executable(&executable).unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            launch_arguments_mode: LaunchArgumentsMode::Custom,
            game_args: vec!["--name".to_string(), "Dungeon Rampage".to_string()],
            ..LauncherConfig::default()
        };

        let summary = launch_command_summary_with_options(&config, None).unwrap();

        assert!(summary.contains(&quote_command_part(
            &launch_executable.display().to_string()
        )));
        assert!(summary.contains("'Dungeon Rampage'"));
        assert!(!summary.contains("<DRH executable>"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn captures_game_stdout_and_stderr_in_session_log() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_executable_names()[0]);
        fs::write(
            &executable,
            "#!/bin/sh\nprintf 'stdout line\\n'\nprintf 'stderr line\\n' >&2\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            ..LauncherConfig::default()
        };

        let mut game = launch_game_with_options(&config, None, Some("V-test")).unwrap();
        let status = game.wait().unwrap();
        let log_path =
            game_logs::finish(&game.session_log, &format!("Exited with status: {status}")).unwrap();
        let contents = game_logs::read(&log_path).unwrap();

        assert!(status.success());
        assert!(contents.contains("stdout line"));
        assert!(contents.contains("stderr line"));
        assert!(contents.contains("Version: V-test"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn sets_the_pre_launch_command_environment_for_the_game() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_executable_names()[0]);
        fs::write(
            &executable,
            "#!/bin/sh\nprintf 'threads=%s name=%s\\n' \"$DRHL_TEST_THREADS\" \"$DRHL_TEST_NAME\"\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();

        for pre_launch_command in [
            "DRHL_TEST_THREADS=1 DRHL_TEST_NAME='Player One'",
            "DRHL_TEST_THREADS=1 DRHL_TEST_NAME='Player One' env",
        ] {
            let config = LauncherConfig {
                install_dir: Some(temp.path().to_path_buf()),
                pre_launch_command: pre_launch_command.to_string(),
                ..LauncherConfig::default()
            };

            let mut game = launch_game_with_options(&config, None, None).unwrap();
            let status = game.wait().unwrap();
            let log_path = game_logs::finish(&game.session_log, "done").unwrap();
            let contents = game_logs::read(&log_path).unwrap();

            assert!(status.success());
            assert!(
                contents.contains("threads=1 name=Player One"),
                "{pre_launch_command}: {contents}"
            );
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn graceful_shutdown_reaches_game_started_by_pre_launch_wrapper() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();

        let term_marker = temp.path().join("game-term-marker");
        let game_started_marker = temp.path().join("game-started-marker");
        let executable = game_dir.join(game_executable_names()[0]);
        fs::write(
            &executable,
            format!(
                "#!/bin/sh\n\
                 trap 'printf term > \"{}\"; exit 0' TERM\n\
                 printf started > \"{}\"\n\
                 while :; do sleep 1; done\n",
                term_marker.display(),
                game_started_marker.display()
            ),
        )
        .unwrap();
        let mut permissions = fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable, permissions).unwrap();

        let wrapper = temp.path().join("pre-launch-wrapper");
        fs::write(
            &wrapper,
            "#!/bin/sh\n\
             \"$@\" &\n\
             child=$!\n\
             wait \"$child\"\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&wrapper).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&wrapper, permissions).unwrap();

        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            pre_launch_command: wrapper.display().to_string(),
            ..LauncherConfig::default()
        };
        let mut game = launch_game_with_options(&config, None, Some("V-test")).unwrap();

        assert!(wait_for_path(&game_started_marker, Duration::from_secs(2)));

        request_graceful_shutdown(&game.child).unwrap();
        let status = game.wait().unwrap();

        assert!(!status.success());
        assert!(wait_for_path(&term_marker, Duration::from_secs(2)));
    }

    #[test]
    fn parses_proc_stat_group_and_state() {
        assert_eq!(
            parse_proc_stat_group_and_state("57517 (Dungeon Rampage Haxe) S 57500 57517 57517 0 0"),
            Some((57517, 'S'))
        );
        assert_eq!(
            parse_proc_stat_group_and_state("12 (foo (bar) baz) Z 1 99 99"),
            Some((99, 'Z'))
        );
        assert_eq!(parse_proc_stat_group_and_state("broken"), None);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn stop_force_kills_sigterm_ignoring_game_after_pre_launch_wrapper_exits() {
        use std::time::Duration;

        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();

        let game_pid_path = temp.path().join("game.pid");
        let game_started_marker = temp.path().join("game-started-marker");
        let executable = game_dir.join(game_executable_names()[0]);
        write_executable_script(
            &executable,
            &format!(
                "#!/bin/sh\n\
                 trap '' TERM\n\
                 printf $$ > \"{}\"\n\
                 printf started > \"{}\"\n\
                 while :; do sleep 1; done\n",
                game_pid_path.display(),
                game_started_marker.display()
            ),
        );

        // prime-run runs the game as a child and waits; it does not exec.
        let wrapper = temp.path().join("prime-run-like");
        write_executable_script(&wrapper, "#!/bin/sh\n\"$@\"\n");

        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            pre_launch_command: wrapper.display().to_string(),
            ..LauncherConfig::default()
        };
        let mut game =
            KillLaunchTree(launch_game_with_options(&config, None, Some("V-test")).unwrap());
        let game = &mut game.0;

        assert!(wait_for_path(&game_started_marker, Duration::from_secs(2)));
        let game_pid = fs::read_to_string(&game_pid_path)
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap();
        assert!(pid_is_alive(game_pid));

        request_graceful_shutdown(&game.child).unwrap();

        let wrapper_exited_while_game_lived = wait_until(Duration::from_secs(2), || {
            let tree_exited = game.try_wait().unwrap().is_some();
            game.child_has_exited() && !tree_exited && pid_is_alive(game_pid)
        });
        assert!(
            wrapper_exited_while_game_lived,
            "wrapper should exit on SIGTERM while the frozen game stays alive"
        );

        force_shutdown(&mut game.child).unwrap();
        assert!(
            wait_until(Duration::from_secs(2), || {
                game.try_wait().unwrap().is_some()
            }),
            "SIGKILL should stop remaining DRH processes after the wrapper has exited"
        );
        assert!(!pid_is_alive(game_pid));
    }

    #[cfg(target_os = "linux")]
    fn wait_for_path(path: &Path, timeout: std::time::Duration) -> bool {
        wait_until(timeout, || path.exists())
    }

    #[cfg(target_os = "linux")]
    fn wait_until(timeout: std::time::Duration, mut predicate: impl FnMut() -> bool) -> bool {
        let started_at = std::time::Instant::now();
        while started_at.elapsed() < timeout {
            if predicate() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        predicate()
    }

    #[cfg(target_os = "linux")]
    fn write_executable_script(path: &Path, contents: &str) {
        use std::os::unix::fs::PermissionsExt;

        fs::write(path, contents).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(target_os = "linux")]
    fn pid_is_alive(pid: i32) -> bool {
        let result = unsafe { libc::kill(pid, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[cfg(target_os = "linux")]
    struct KillLaunchTree(RunningGame);

    #[cfg(target_os = "linux")]
    impl Drop for KillLaunchTree {
        fn drop(&mut self) {
            let _ = force_shutdown(&mut self.0.child);
            let started_at = std::time::Instant::now();
            while started_at.elapsed() < std::time::Duration::from_millis(500) {
                if self.0.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    fn create_executable(path: &Path) {
        if cfg!(target_os = "macos") {
            let macos_dir = path.join("Contents").join("MacOS");
            fs::create_dir_all(&macos_dir).unwrap();
            let executable_name = path.file_stem().unwrap();
            fs::write(macos_dir.join(executable_name), "").unwrap();
        } else {
            fs::write(path, "").unwrap();
        }
    }
}
