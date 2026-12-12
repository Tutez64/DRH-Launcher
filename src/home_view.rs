use std::sync::Mutex;

use crate::config::{LaunchArgumentsMode, LauncherConfig};
use crate::github_releases::PlatformRelease;
use crate::home_art;
use crate::home_notices;
use crate::install_state::InstallState;
use crate::mods::library::{Library, passes_mods};
use crate::paths;
use crate::preview;
use crate::steam_buildid;
use crate::steam_players;
use crate::{
    AppWindow, HomeLaunchPart, StatusKind, game_install, game_launch, install_metadata,
    launch_options, release_update_available, rollback_blocked_update_version,
};
use slint::{ModelRc, VecModel};

static LATEST_KNOWN_DRH_RELEASE: Mutex<Option<PlatformRelease>> = Mutex::new(None);

#[cfg(test)]
static LATEST_RELEASE_TEST_LOCK: Mutex<()> = Mutex::new(());

const HOME_ERROR_MAX_LEN: usize = 80;
const HOME_ERROR_LOGS_SUFFIX: &str = " See Settings → Logs for details.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum HomeMessage {
    Ready,
    Running,
    Progress(String),
    Installed { version: String },
    Stopped,
    Exited,
    ConfigWarning(String),
    Notice(String),
    Error(String),
    UpdateCheckFailed(String),
}

impl HomeMessage {
    pub(crate) fn progress(text: impl Into<String>) -> Self {
        Self::Progress(text.into())
    }

    pub(crate) fn error(text: impl Into<String>) -> Self {
        Self::Error(text.into())
    }

    pub(crate) fn notice(text: impl Into<String>) -> Self {
        Self::Notice(text.into())
    }

    fn support_text(&self, _version_text: &str) -> Option<String> {
        match self {
            Self::Ready | Self::Running => None,
            Self::Progress(text) => Some(text.clone()),
            Self::Installed { version } => Some(format!("Installed {version}.")),
            Self::Stopped => Some("DRH has stopped.".to_string()),
            Self::Exited => Some("DRH exited.".to_string()),
            Self::ConfigWarning(warning) => Some(format!("Configuration warning: {warning}")),
            Self::Notice(text) => Some(text.clone()),
            Self::Error(text) | Self::UpdateCheckFailed(text) => {
                Some(format_home_error_message(text))
            }
        }
    }

    /// What its support text says, for its color.
    fn support_kind(&self) -> StatusKind {
        match self {
            Self::Ready | Self::Running | Self::Progress(_) | Self::Stopped | Self::Exited => {
                StatusKind::Neutral
            }
            Self::Installed { .. } => StatusKind::Owned,
            Self::ConfigWarning(_) | Self::Notice(_) => StatusKind::Attention,
            Self::Error(_) | Self::UpdateCheckFailed(_) => StatusKind::Problem,
        }
    }

    fn uses_release_overlay(&self) -> bool {
        matches!(
            self,
            Self::Ready | Self::Running | Self::Installed { .. } | Self::Stopped | Self::Exited
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HomeActivity {
    Idle,
    CheckingUpdates,
    Updating,
    Playing { stopping: bool },
}

pub(crate) struct HomeViewState {
    pub(crate) install_status: String,
    pub(crate) install_action_text: String,
    pub(crate) install_action_enabled: bool,
    pub(crate) version_status: String,
    pub(crate) home_support_text: String,
    /// What the support text says: up to date, something to do, a problem.
    pub(crate) support_kind: StatusKind,
    /// An install, update, repair or restore is running.
    pub(crate) busy: bool,
    pub(crate) update_check_text: String,
    pub(crate) update_check_enabled: bool,
    pub(crate) open_install_folder_enabled: bool,
    pub(crate) open_logs_folder_enabled: bool,
    pub(crate) restore_previous_enabled: bool,
    pub(crate) restore_previous_text: String,
    pub(crate) reinstall_current_enabled: bool,
    pub(crate) reinstall_current_text: String,
    /// What Play launches besides the game: see `launch_parts`.
    pub(crate) launch_parts: Vec<HomeLaunchPart>,
}

pub(crate) fn refresh_home_state(ui: &AppWindow, config: &LauncherConfig, message: HomeMessage) {
    let state = home_view_state_from_cache(config, HomeActivity::Idle, &message);
    apply_home_view_state(ui, state);
    // Here and not while an operation runs: the game's files are whole again.
    home_art::refresh(ui, config);
    home_notices::apply_home_notices_view(ui, config);
    apply_player_count_view(ui);
}

pub(crate) fn apply_updating_home_state(
    ui: &AppWindow,
    config: &LauncherConfig,
    message: impl Into<String>,
) {
    let state = home_view_state_from_cache(
        config,
        HomeActivity::Updating,
        &HomeMessage::progress(message),
    );
    apply_home_view_state(ui, state);
    home_notices::apply_home_notices_view(ui, config);
    apply_player_count_view(ui);
}

pub(crate) fn apply_playing_home_state(
    ui: &AppWindow,
    config: &LauncherConfig,
    message: HomeMessage,
    stopping: bool,
) {
    let state = home_view_state_from_cache(config, HomeActivity::Playing { stopping }, &message);
    apply_home_view_state(ui, state);
    home_notices::apply_home_notices_view(ui, config);
    apply_player_count_view(ui);
}

pub(crate) fn remember_latest_drh_release(release: &PlatformRelease) {
    let version = release.version.trim();
    if version.is_empty() {
        return;
    }
    *lock_latest_known_drh_release() = Some(release.clone());
}

pub(crate) fn forget_latest_drh_release() {
    *lock_latest_known_drh_release() = None;
}

pub(crate) fn home_view_state_from_cache(
    config: &LauncherConfig,
    activity: HomeActivity,
    message: &HomeMessage,
) -> HomeViewState {
    let latest_release = cached_latest_drh_release();
    home_view_state(config, latest_release.as_ref(), activity, message)
}

pub(crate) fn official_update_warning(config: &LauncherConfig) -> String {
    steam_buildid::official_update_text(
        steam_buildid::installed_release_steam_buildid(config),
        steam_buildid::cached_official_public_buildid(),
        installed_active_release_version(config).as_deref(),
        latest_known_drh_version().as_deref(),
    )
}

pub(crate) fn apply_player_count_view(ui: &AppWindow) {
    match steam_players::cached_player_count() {
        Some(count) => {
            ui.set_steam_players_count(count.to_string().into());
            ui.set_steam_players_detail(steam_players::players_detail_text(count).into());
        }
        None => {
            ui.set_steam_players_count(String::new().into());
            ui.set_steam_players_detail(String::new().into());
        }
    }
}

fn latest_known_drh_version() -> Option<String> {
    cached_latest_drh_release().map(|release| release.version)
}

pub(crate) fn cached_latest_drh_release() -> Option<PlatformRelease> {
    lock_latest_known_drh_release().clone()
}

fn lock_latest_known_drh_release() -> std::sync::MutexGuard<'static, Option<PlatformRelease>> {
    LATEST_KNOWN_DRH_RELEASE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn restore_previous_version_text(config: &LauncherConfig) -> String {
    restore_previous_release_version(config)
        .map(|version| format!("Restore {version}"))
        .unwrap_or_else(|| "Restore previous".to_string())
}

pub(crate) fn restore_previous_version_available(config: &LauncherConfig) -> bool {
    let install_dir = config.effective_install_dir();

    restore_previous_release_version(config).is_some()
        && paths::previous_game_dir(&install_dir).exists()
}

pub(crate) fn restore_previous_release_version(config: &LauncherConfig) -> Option<String> {
    let state = install_metadata::InstalledState::load(&config.effective_install_dir()).ok()?;
    state.previous.map(|previous| previous.version)
}

fn reinstall_current_version_text(config: &LauncherConfig) -> String {
    installed_active_release_version(config)
        .map(|version| format!("Reinstall {version}"))
        .unwrap_or_else(|| "Reinstall current".to_string())
}

fn reinstall_current_version_available(config: &LauncherConfig) -> bool {
    installed_active_release_version(config).is_some()
}

pub(crate) fn installed_active_release_version(config: &LauncherConfig) -> Option<String> {
    install_metadata::InstalledState::load(&config.effective_install_dir())
        .ok()
        .map(|state| state.active.version)
}

pub(crate) fn home_view_state(
    config: &LauncherConfig,
    latest_release: Option<&PlatformRelease>,
    activity: HomeActivity,
    message: &HomeMessage,
) -> HomeViewState {
    let install_dir = config.effective_install_dir();
    let status = game_install::inspect_install(Some(&install_dir));
    let version_status = status.version_text();

    let mut state = HomeViewState {
        install_status: status.status_text(),
        install_action_text: status.state.primary_action().to_string(),
        install_action_enabled: true,
        version_status: version_status.clone(),
        home_support_text: version_status.clone(),
        support_kind: StatusKind::Neutral,
        busy: false,
        update_check_text: "Check for updates".to_string(),
        update_check_enabled: true,
        open_install_folder_enabled: install_dir.exists(),
        open_logs_folder_enabled: paths::logs_dir(&install_dir).exists()
            || paths::launcher_log_file(&install_dir).exists(),
        restore_previous_enabled: restore_previous_version_available(config),
        restore_previous_text: restore_previous_version_text(config),
        reinstall_current_enabled: reinstall_current_version_available(config),
        reinstall_current_text: reinstall_current_version_text(config),
        launch_parts: launch_parts_for(config, &status),
    };

    let show_release_overlay =
        matches!(activity, HomeActivity::Idle | HomeActivity::CheckingUpdates)
            && message.uses_release_overlay();

    let mut used_overlay = false;
    if show_release_overlay && let Some(release) = latest_release {
        apply_release_to_home_view_state(&mut state, config, &status, release);
        used_overlay = true;
    }

    if let HomeMessage::UpdateCheckFailed(error) = message
        && status.state == InstallState::Installed
    {
        state.install_status = InstallState::LaunchableButMaybeOutdated
            .status_text()
            .to_string();
        state.install_action_text = InstallState::LaunchableButMaybeOutdated
            .primary_action()
            .to_string();
        state.home_support_text = format_home_error_message(error);
        state.support_kind = StatusKind::Problem;
        used_overlay = true;
    }

    if !used_overlay {
        if let Some(text) = message.support_text(&version_status) {
            state.home_support_text = text;
            state.support_kind = message.support_kind();
        } else if *message == HomeMessage::Ready
            && let Some(reason) = status.reason.as_deref().filter(|reason| !reason.is_empty())
        {
            state.home_support_text = format_home_error_message(reason);
            state.support_kind = StatusKind::Problem;
        }
    }

    apply_activity(&mut state, activity);
    state
}

fn apply_activity(state: &mut HomeViewState, activity: HomeActivity) {
    match activity {
        HomeActivity::Idle => {}
        HomeActivity::CheckingUpdates => {
            state.update_check_enabled = false;
            state.update_check_text = "Checking...".to_string();
        }
        HomeActivity::Updating => {
            state.install_status = InstallState::Updating.status_text().to_string();
            state.install_action_text = InstallState::Updating.primary_action().to_string();
            state.install_action_enabled = false;
            state.busy = true;
            state.update_check_enabled = false;
            state.restore_previous_enabled = false;
            state.reinstall_current_enabled = false;
        }
        HomeActivity::Playing { stopping } => {
            state.install_status = InstallState::Playing.status_text().to_string();
            state.install_action_text = InstallState::Playing.primary_action().to_string();
            state.install_action_enabled = !stopping;
            state.update_check_enabled = false;
            state.restore_previous_enabled = false;
            state.reinstall_current_enabled = false;
        }
    }
}

fn apply_release_to_home_view_state(
    state: &mut HomeViewState,
    config: &LauncherConfig,
    status: &game_install::InstallStatus,
    release: &PlatformRelease,
) {
    match status.state {
        InstallState::Installed | InstallState::LaunchableButMaybeOutdated => {
            match status.installed_version.as_deref() {
                Some(installed_version) if release_update_available(config, status, release) => {
                    state.install_status = InstallState::UpdateAvailable.status_text().to_string();
                    state.install_action_text =
                        InstallState::UpdateAvailable.primary_action().to_string();
                    state.home_support_text = if !config.drh_previews
                        && preview::is_preview(installed_version)
                        && !preview::is_newer(&release.version, installed_version)
                    {
                        format!(
                            "Previews are off: Update goes back from {installed_version} to the latest release, {}.",
                            release.version
                        )
                    } else {
                        format!(
                            "Update available: installed {installed_version}, latest {}.",
                            release.version
                        )
                    };
                    state.support_kind = StatusKind::Attention;
                }
                Some(installed_version)
                    if rollback_blocked_update_version(config).as_deref()
                        == Some(release.version.as_str()) =>
                {
                    state.home_support_text = format!(
                        "You restored {installed_version}. Update {} is skipped until a newer release is available.",
                        release.version
                    );
                }
                Some(installed_version) => {
                    state.home_support_text = format!("You are up to date: {installed_version}.");
                    state.support_kind = StatusKind::Owned;
                }
                None => {
                    state.home_support_text = format!(
                        "Latest available version: {}. Installed version unknown.",
                        release.version
                    );
                }
            }
        }
        InstallState::NotInstalled => {
            state.home_support_text = format!("Latest available version: {}.", release.version);
        }
        InstallState::BrokenInstall => {
            state.home_support_text = format!(
                "Latest available version: {}. Repair is required.",
                release.version
            );
            state.support_kind = StatusKind::Attention;
        }
        InstallState::UpdateAvailable | InstallState::Updating | InstallState::Playing => {}
    }
}

pub(crate) fn apply_home_view_state(ui: &AppWindow, state: HomeViewState) {
    ui.set_install_status(state.install_status.into());
    ui.set_install_action_text(state.install_action_text.into());
    ui.set_install_action_enabled(state.install_action_enabled);
    ui.set_version_status(state.version_status.into());
    ui.set_home_support_text(state.home_support_text.into());
    ui.set_home_support_kind(state.support_kind);
    ui.set_home_busy(state.busy);
    if !state.busy {
        ui.set_home_progress(PROGRESS_UNKNOWN);
    }
    ui.set_update_check_text(state.update_check_text.into());
    ui.set_update_check_enabled(state.update_check_enabled);
    ui.set_open_install_folder_enabled(state.open_install_folder_enabled);
    ui.set_open_logs_folder_enabled(state.open_logs_folder_enabled);
    ui.set_restore_previous_enabled(state.restore_previous_enabled);
    ui.set_restore_previous_text(state.restore_previous_text.into());
    ui.set_reinstall_current_enabled(state.reinstall_current_enabled);
    ui.set_reinstall_current_text(state.reinstall_current_text.into());
    ui.set_home_launch_parts(ModelRc::new(VecModel::from(state.launch_parts)));
}

/// Shows again what Play launches, as Home comes back into view: mods and
/// options are changed on their own pages.
pub(crate) fn refresh_home_launch_parts(ui: &AppWindow, config: &LauncherConfig) {
    let status = game_install::inspect_install(Some(&config.effective_install_dir()));
    let parts = launch_parts_for(config, &status);
    ui.set_home_launch_parts(ModelRc::new(VecModel::from(parts)));
}

/// None while the installed version is unknown: the header then reads
/// `Version: unknown`, as it did.
fn launch_parts_for(
    config: &LauncherConfig,
    status: &game_install::InstallStatus,
) -> Vec<HomeLaunchPart> {
    status
        .installed_version
        .as_deref()
        .map(|version| launch_parts(config, version))
        .unwrap_or_default()
}

/// What Play launches, as Home's header shows it under its title, each a
/// link to the page that sets it: the installed `version`, which Versions
/// then selects; the mods it passes, counted as Mods counts the enabled
/// ones; the frame rate when one is chosen rather than left to the game;
/// arguments other than the recommended ones; the pre-launch command. Only
/// the version when it launches the game as it comes.
pub(crate) fn launch_parts(config: &LauncherConfig, version: &str) -> Vec<HomeLaunchPart> {
    let mut parts = vec![HomeLaunchPart {
        text: version.into(),
        page: page::VERSIONS,
        version: version.into(),
    }];
    let Some(install_dir) = config.install_dir.as_deref() else {
        return parts;
    };
    let launch_options = launch_options::load_installed_launch_options(config);
    let args = config.effective_game_args(launch_options.as_ref());
    let part = |text: String, page: i32| HomeLaunchPart {
        text: text.into(),
        page,
        version: Default::default(),
    };

    if passes_mods(install_dir, &args) {
        let library = Library::new(install_dir);
        let enabled = library.enabled();
        let count = library
            .scan()
            .unwrap_or_default()
            .iter()
            .filter(|m| enabled.contains(&m.id))
            .count();
        match count {
            0 => {}
            1 => parts.push(part("1 mod".to_string(), page::MODS)),
            count => parts.push(part(format!("{count} mods"), page::MODS)),
        }
    }

    if let Some(frame_rate) = launch_options
        .as_ref()
        .and_then(|options| options.frame_rate.as_ref())
    {
        let resolved = config.frame_rate.resolved_argument(frame_rate);
        if resolved != "auto" {
            parts.push(part(format!("{resolved} FPS"), page::OPTIONS));
        }
    }

    match config.launch_arguments_mode {
        LaunchArgumentsMode::GameDefaults => {
            parts.push(part(
                "the game's default arguments".to_string(),
                page::OPTIONS,
            ));
        }
        LaunchArgumentsMode::Custom => {
            parts.push(part("custom arguments".to_string(), page::OPTIONS));
        }
        LaunchArgumentsMode::Recommended if !config.game_args.is_empty() => {
            parts.push(part("extra arguments".to_string(), page::OPTIONS));
        }
        LaunchArgumentsMode::Recommended => {}
    }

    if let Some(label) = game_launch::pre_launch_label(&config.pre_launch_command) {
        parts.push(part(label, page::OPTIONS));
    }

    parts
}

/// The pages, as the UI's `active-page` numbers them.
pub(crate) mod page {
    pub(crate) const HOME: i32 = 0;
    pub(crate) const OPTIONS: i32 = 1;
    pub(crate) const VERSIONS: i32 = 2;
    pub(crate) const MODS: i32 = 3;
    pub(crate) const SETTINGS: i32 = 4;
}

/// Shows what went wrong with an action at the top of the page it was started
/// on, where the player still is. `retry`: the banner offers to try again.
/// Home's own actions report on its line instead.
pub(crate) fn show_page_error(ui: &AppWindow, page: i32, message: impl Into<String>, retry: bool) {
    ui.set_page_error(message.into().into());
    ui.set_page_error_page(page);
    ui.set_page_error_retry(retry);
}

/// Takes down the page's banner, once what failed went through.
pub(crate) fn clear_page_error(ui: &AppWindow, page: i32) {
    if ui.get_page_error_page() == page {
        ui.set_page_error("".into());
        ui.set_page_error_page(-1);
    }
}

/// What the bar of a running operation shows outside a download: that it
/// runs, and not how far it is.
const PROGRESS_UNKNOWN: f32 = -1.0;

/// Shows how far a download is, from 0 to 1, with the message that says it.
/// `None` is a step whose length is not known.
pub(crate) fn set_download_progress(ui: &AppWindow, message: String, fraction: Option<f32>) {
    ui.set_home_progress(fraction.map_or(PROGRESS_UNKNOWN, |fraction| fraction.clamp(0.0, 1.0)));
    set_status_message(ui, HomeMessage::progress(message));
}

pub(crate) fn set_status_message(ui: &AppWindow, message: HomeMessage) {
    let version_text = ui.get_version_status();
    let text = message
        .support_text(&version_text)
        .unwrap_or(version_text.to_string());
    ui.set_home_support_text(text.into());
    ui.set_home_support_kind(message.support_kind());
}

fn format_home_error_message(message: &str) -> String {
    let available = HOME_ERROR_MAX_LEN.saturating_sub(HOME_ERROR_LOGS_SUFFIX.len() + 1);
    let (body, ellipsis) = if message.len() <= available {
        (message, "")
    } else {
        let truncated = truncate_at_word_boundary(message, available);
        (truncated, "…")
    };
    let separator = if body.ends_with(['.', '!', '?']) || !ellipsis.is_empty() {
        ""
    } else {
        "."
    };
    format!("{body}{ellipsis}{separator}{HOME_ERROR_LOGS_SUFFIX}")
}

fn truncate_at_word_boundary(message: &str, max_len: usize) -> &str {
    if message.len() <= max_len {
        return message;
    }

    let mut end = max_len;
    while end > 0 && !message.is_char_boundary(end) {
        end -= 1;
    }

    message[..end]
        .rfind([' ', ',', ';', ':'])
        .map(|index| &message[..index])
        .unwrap_or(&message[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_releases::{ReleaseAsset, ReleaseMetadataSource};
    use crate::install_metadata::{InstalledRelease, InstalledState};
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn only_a_running_operation_is_busy() {
        let temp_dir = tempdir().unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp_dir.path().to_path_buf()),
            ..LauncherConfig::default()
        };
        let busy = |activity| home_view_state(&config, None, activity, &HomeMessage::Ready).busy;

        assert!(busy(HomeActivity::Updating));
        assert!(!busy(HomeActivity::Idle));
        assert!(!busy(HomeActivity::CheckingUpdates));
        assert!(!busy(HomeActivity::Playing { stopping: false }));
    }

    #[test]
    fn truncates_long_home_errors_and_points_to_logs() {
        let message = "Could not download a very long archive name that should not take over the entire home support area of the launcher UI";

        let formatted = format_home_error_message(message);

        assert!(formatted.ends_with(HOME_ERROR_LOGS_SUFFIX));
        assert!(formatted.starts_with("Could not download a very long archive name"));
        assert!(formatted.contains('…'));
        assert!(formatted.len() <= HOME_ERROR_MAX_LEN + HOME_ERROR_LOGS_SUFFIX.len() + 4);
    }

    #[test]
    fn keeps_short_home_errors_with_logs_suffix() {
        let message = "Could not open logs folder: denied";

        assert_eq!(
            HomeMessage::error(message)
                .support_text("Version: V1")
                .as_deref(),
            Some("Could not open logs folder: denied. See Settings → Logs for details.")
        );
    }

    #[test]
    fn ready_and_progress_messages_do_not_use_prefix_matching() {
        assert_eq!(HomeMessage::Ready.support_text("Version: V1"), None);
        assert_eq!(
            HomeMessage::progress("Extracting archive...").support_text("Version: V1"),
            Some("Extracting archive...".to_string())
        );
        assert_eq!(
            HomeMessage::Installed {
                version: "V2".to_string()
            }
            .support_text("Version: V1"),
            Some("Installed V2.".to_string())
        );
    }

    #[test]
    fn cached_latest_release_keeps_update_available_after_refresh() {
        let _test_guard = LATEST_RELEASE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *lock_latest_known_drh_release() = None;

        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, "").unwrap();
        }
        InstalledState {
            active: InstalledRelease {
                version: "V9".to_string(),
                platform: "linux-x64".to_string(),
                source: "Tutez64/DRHL-Release-Fixtures".to_string(),
                release_url: "https://example.test/V9".to_string(),
                archive: "archive-V9.tar.gz".to_string(),
                archive_sha256: "abc123".to_string(),
                archive_size: 123,
                installed_at: "unix:0".to_string(),
                launch_options: None,
                steam_buildid: None,
            },
            previous: None,
            blocked_update_version: None,
        }
        .save(temp.path())
        .unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            pre_launch_command: "prime-run".to_string(),
            ..LauncherConfig::default()
        };
        let launch_line = |state: &HomeViewState| -> Vec<String> {
            state
                .launch_parts
                .iter()
                .map(|part| part.text.to_string())
                .collect()
        };

        let without_cache =
            home_view_state_from_cache(&config, HomeActivity::Idle, &HomeMessage::Ready);
        assert_eq!(without_cache.install_action_text, "Play");
        assert_eq!(launch_line(&without_cache), ["V9", "prime-run"]);
        // The header says what is installed, whatever the main button is.
        let playing = home_view_state_from_cache(
            &config,
            HomeActivity::Playing { stopping: false },
            &HomeMessage::Ready,
        );
        assert_eq!(launch_line(&playing), ["V9", "prime-run"]);

        assert_eq!(without_cache.support_kind, StatusKind::Neutral);

        remember_latest_drh_release(&test_release("V9"));
        let up_to_date =
            home_view_state_from_cache(&config, HomeActivity::Idle, &HomeMessage::Ready);
        assert_eq!(up_to_date.home_support_text, "You are up to date: V9.");
        assert_eq!(up_to_date.support_kind, StatusKind::Owned);

        remember_latest_drh_release(&test_release("V10"));
        let with_cache =
            home_view_state_from_cache(&config, HomeActivity::Idle, &HomeMessage::Ready);
        assert_eq!(with_cache.install_action_text, "Update");
        assert_eq!(launch_line(&with_cache), ["V9", "prime-run"]);
        assert_eq!(with_cache.support_kind, StatusKind::Attention);
        assert_eq!(
            with_cache.install_status,
            InstallState::UpdateAvailable.status_text()
        );

        let error_state = home_view_state_from_cache(
            &config,
            HomeActivity::Idle,
            &HomeMessage::error("Could not restore previous version: denied"),
        );
        assert!(
            error_state
                .home_support_text
                .starts_with("Could not restore previous version")
        );
        assert!(!error_state.home_support_text.contains("Update available"));
        assert_eq!(error_state.support_kind, StatusKind::Problem);

        let failed_check = home_view_state_from_cache(
            &config,
            HomeActivity::Idle,
            &HomeMessage::UpdateCheckFailed(
                "Could not check GitHub releases: connection reset".to_string(),
            ),
        );
        assert_eq!(
            failed_check.install_status,
            InstallState::LaunchableButMaybeOutdated.status_text()
        );
        assert_eq!(
            failed_check.install_action_text,
            InstallState::LaunchableButMaybeOutdated.primary_action()
        );
        assert!(
            failed_check
                .home_support_text
                .contains("Could not check GitHub releases")
        );
        assert!(!failed_check.home_support_text.contains("Update available"));
        assert_eq!(failed_check.support_kind, StatusKind::Problem);

        *lock_latest_known_drh_release() = None;
    }

    #[test]
    fn says_what_play_launches() {
        let install = tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = install.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let manifest = |id: &str| {
            serde_json::json!({ "id": id, "name": id, "version": "1.0.0", "author": "me", "description": "d" })
                .to_string()
        };
        for id in ["api", "alpha", "beta", "gamma"] {
            write(&format!("mods/{id}/mod.json"), &manifest(id));
        }
        let enable = |ids: &[&str]| {
            let mods: Vec<_> = ids
                .iter()
                .map(|id| serde_json::json!({ "id": id }))
                .collect();
            write(
                "mods/enabled.json",
                &serde_json::json!({ "mods": mods }).to_string(),
            );
        };
        // Without the version, which always comes first.
        let parts = |config: &LauncherConfig| -> Vec<(String, i32)> {
            let parts = launch_parts(config, "V20");
            let version = &parts[0];
            assert_eq!(
                (
                    version.text.as_str(),
                    version.page,
                    version.version.as_str()
                ),
                ("V20", page::VERSIONS, "V20")
            );
            parts[1..]
                .iter()
                .map(|part| (part.text.to_string(), part.page))
                .collect()
        };
        let mut config = LauncherConfig {
            install_dir: Some(install.path().to_path_buf()),
            ..LauncherConfig::default()
        };

        // The enabled mods, as Mods counts them: the API is one.
        enable(&["api", "alpha", "beta"]);
        assert_eq!(parts(&config), [("3 mods".to_string(), page::MODS)]);
        enable(&[]);
        assert!(parts(&config).is_empty());

        // The options set away from their default, each opening Options.
        enable(&["api"]);
        config.launch_arguments_mode = LaunchArgumentsMode::Custom;
        config.pre_launch_command = "DRH_RENDER_THREADS=1 prime-run".to_string();
        assert_eq!(
            parts(&config),
            [
                ("1 mod".to_string(), page::MODS),
                ("custom arguments".to_string(), page::OPTIONS),
                ("prime-run".to_string(), page::OPTIONS),
            ]
        );
        config.launch_arguments_mode = LaunchArgumentsMode::Recommended;
        config.game_args = vec!["--want-zoom".to_string()];
        config.pre_launch_command.clear();
        assert_eq!(
            parts(&config)[1..],
            [("extra arguments".to_string(), page::OPTIONS)]
        );

        // Its own folder named in the arguments: Play passes no mods of the launcher's.
        config.game_args = vec!["--mods-dir".to_string(), "/elsewhere".to_string()];
        assert_eq!(
            parts(&config),
            [("extra arguments".to_string(), page::OPTIONS)]
        );
    }

    #[test]
    fn offers_to_go_back_to_the_release_once_previews_are_off() {
        let temp = tempdir().unwrap();
        let game_dir = paths::game_dir(temp.path());
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, "").unwrap();
        }
        InstalledState {
            active: InstalledRelease {
                version: "V21-preview.2".to_string(),
                platform: "linux-x64".to_string(),
                source: "Tutez64/Dungeon-Rampage-Haxe".to_string(),
                release_url: "https://example.test/V21-preview.2".to_string(),
                archive: "archive.tar.gz".to_string(),
                archive_sha256: "abc123".to_string(),
                archive_size: 123,
                installed_at: "unix:0".to_string(),
                launch_options: None,
                steam_buildid: None,
            },
            previous: None,
            blocked_update_version: None,
        }
        .save(temp.path())
        .unwrap();
        let config = |drh_previews| LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            drh_previews,
            ..LauncherConfig::default()
        };
        let state = |drh_previews, latest: &str| {
            home_view_state(
                &config(drh_previews),
                Some(&test_release(latest)),
                HomeActivity::Idle,
                &HomeMessage::Ready,
            )
        };

        let back = state(false, "V20");
        assert_eq!(back.install_action_text, "Update");
        assert_eq!(
            back.home_support_text,
            "Previews are off: Update goes back from V21-preview.2 to the latest release, V20."
        );

        let released = state(false, "V21");
        assert_eq!(
            released.home_support_text,
            "Update available: installed V21-preview.2, latest V21."
        );

        let up_to_date = state(true, "V21-preview.2");
        assert_eq!(up_to_date.install_action_text, "Play");
        assert_eq!(
            up_to_date.home_support_text,
            "You are up to date: V21-preview.2."
        );
    }

    fn test_release(version: &str) -> PlatformRelease {
        PlatformRelease {
            version: version.to_string(),
            name: format!("Dungeon Rampage Haxe {version}"),
            html_url: format!("https://example.test/{version}"),
            metadata_source: ReleaseMetadataSource::GitHubAssetFallback,
            launch_options: None,
            steam_buildid: None,
            asset: ReleaseAsset {
                platform_id: "linux-x64".to_string(),
                name: format!("Dungeon.Rampage.Haxe.{version}.Linux.tar.gz"),
                download_url: "https://example.test/archive.tar.gz".to_string(),
                size: 123,
                digest: Some("sha256:abc123".to_string()),
            },
        }
    }
}
