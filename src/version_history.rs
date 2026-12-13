use std::sync::{Arc, Mutex};
use std::thread;

use crate::changelog_markdown::markdown_blocks;
use crate::config::LauncherConfig;
use crate::github_releases::{
    PlatformRelease, PlatformReleaseHistoryEntry, RepositoryAsset, RepositoryRelease,
    discover_latest_platform_release, discover_platform_release_history,
    discover_repository_release_history,
};
use crate::home_view::{
    clear_page_error, installed_active_release_version, page, restore_previous_release_version,
    show_page_error,
};
use crate::install_state::InstallState;
use crate::platform::Platform;
use crate::preview;
use crate::release_source::ReleaseSource;
use crate::{AppWindow, StatusKind, VersionEntryView, bytes, diagnostics, log_for_config};
use slint::{ComponentHandle, ModelRc, VecModel};

pub(crate) fn start_version_history_refresh(
    ui: &AppWindow,
    config: LauncherConfig,
    app_shutting_down: std::sync::Arc<std::sync::atomic::AtomicBool>,
    release_source: ReleaseSource,
    drh_version_history: Arc<Mutex<Vec<PlatformReleaseHistoryEntry>>>,
    launcher_version_history: Arc<Mutex<Vec<RepositoryRelease>>>,
    pending_drh_version_install: Arc<Mutex<Option<String>>>,
) {
    log_for_config(
        &config,
        diagnostics::LogLevel::Info,
        "Checking release history.",
    );
    ui.set_refresh_version_history_enabled(false);
    ui.set_version_history_loading(true);
    clear_page_error(ui, page::VERSIONS);
    ui.set_selected_version_action_enabled(false);

    let ui = ui.as_weak();
    thread::spawn(move || {
        let platform = Platform::current();
        let drh_result = discover_platform_release_history(&release_source, platform);
        let launcher_source = ReleaseSource::launcher();
        let launcher_result = discover_repository_release_history(&launcher_source);

        let log_status = match (&drh_result, &launcher_result) {
            (Ok(drh), Ok(launcher)) => {
                format!(
                    "Loaded {} DRH release(s) and {} DRH Launcher release(s).",
                    drh.len(),
                    launcher.len()
                )
            }
            (Err(drh_error), Ok(launcher)) => {
                format!(
                    "Loaded {} DRH Launcher release(s), but DRH history failed: {drh_error}",
                    launcher.len()
                )
            }
            (Ok(drh), Err(launcher_error)) => {
                format!(
                    "Loaded {} DRH release(s), but DRH Launcher history failed: {launcher_error}",
                    drh.len()
                )
            }
            (Err(drh_error), Err(launcher_error)) => {
                format!(
                    "Could not load release history. DRH: {drh_error}. DRH Launcher: {launcher_error}"
                )
            }
        };
        let status = match (&drh_result, &launcher_result) {
            (Ok(_), Ok(_)) => String::new(),
            (Err(drh_error), Ok(_)) => {
                format!("Could not load DRH releases: {drh_error}")
            }
            (Ok(_), Err(launcher_error)) => {
                format!("Could not load DRH Launcher releases: {launcher_error}")
            }
            (Err(drh_error), Err(launcher_error)) => {
                format!(
                    "Could not load release history. DRH: {drh_error}. DRH Launcher: {launcher_error}"
                )
            }
        };
        let level = if drh_result.is_ok() || launcher_result.is_ok() {
            diagnostics::LogLevel::Info
        } else {
            diagnostics::LogLevel::Error
        };
        log_for_config(&config, level, &log_status);

        let drh_entries = drh_result.ok();
        let launcher_entries = launcher_result.ok();

        let event_config = config.clone();
        crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
            let Some(ui) = ui.upgrade() else {
                return;
            };

            if let Some(entries) = drh_entries {
                drh_version_history
                    .lock()
                    .expect("DRH version history lock poisoned")
                    .clone_from(&entries);
            }
            if let Some(entries) = launcher_entries {
                launcher_version_history
                    .lock()
                    .expect("launcher version history lock poisoned")
                    .clone_from(&entries);
            }
            pending_drh_version_install
                .lock()
                .expect("pending DRH version install lock poisoned")
                .take();
            if !status.is_empty() {
                show_page_error(&ui, page::VERSIONS, status, true);
            }
            ui.set_version_history_loading(false);
            ui.set_refresh_version_history_enabled(true);
            refresh_version_history_selection(
                &ui,
                &event_config,
                &drh_version_history,
                &launcher_version_history,
                &pending_drh_version_install,
            );
        });
    });
}

pub(crate) fn refresh_version_history_selection(
    ui: &AppWindow,
    config: &LauncherConfig,
    drh_version_history: &Arc<Mutex<Vec<PlatformReleaseHistoryEntry>>>,
    launcher_version_history: &Arc<Mutex<Vec<RepositoryRelease>>>,
    pending_drh_version_install: &Arc<Mutex<Option<String>>>,
) {
    let drh_entries = drh_version_history
        .lock()
        .expect("DRH version history lock poisoned")
        .clone();
    let launcher_entries = launcher_version_history
        .lock()
        .expect("launcher version history lock poisoned")
        .clone();
    let pending_version = pending_drh_version_install
        .lock()
        .expect("pending DRH version install lock poisoned")
        .clone();

    let latest_index = latest_drh_release_index(&drh_entries);
    let drh_views = drh_entries
        .iter()
        .enumerate()
        .map(|(index, entry)| drh_version_entry_view(config, entry, Some(index) == latest_index))
        .collect::<Vec<_>>();
    ui.set_drh_version_list_label(release_list_label("DRH releases", drh_views.len()).into());
    ui.set_drh_version_entries(ModelRc::new(VecModel::from(drh_views)));

    let launcher_views = launcher_entries
        .iter()
        .enumerate()
        .map(|(index, release)| launcher_version_entry_view(release, index))
        .collect::<Vec<_>>();
    ui.set_launcher_version_list_label(
        release_list_label("DRH Launcher releases", launcher_views.len()).into(),
    );
    ui.set_launcher_version_entries(ModelRc::new(VecModel::from(launcher_views)));

    apply_selected_version_view(
        ui,
        config,
        &drh_entries,
        &launcher_entries,
        pending_version.as_deref(),
    );
}

pub(crate) fn refresh_selected_version_view(
    ui: &AppWindow,
    config: &LauncherConfig,
    drh_version_history: &Arc<Mutex<Vec<PlatformReleaseHistoryEntry>>>,
    launcher_version_history: &Arc<Mutex<Vec<RepositoryRelease>>>,
    pending_drh_version_install: &Arc<Mutex<Option<String>>>,
) {
    let drh_entries = drh_version_history
        .lock()
        .expect("DRH version history lock poisoned")
        .clone();
    let launcher_entries = launcher_version_history
        .lock()
        .expect("launcher version history lock poisoned")
        .clone();
    let pending_version = pending_drh_version_install
        .lock()
        .expect("pending DRH version install lock poisoned")
        .clone();

    apply_selected_version_view(
        ui,
        config,
        &drh_entries,
        &launcher_entries,
        pending_version.as_deref(),
    );
}

fn apply_selected_version_view(
    ui: &AppWindow,
    config: &LauncherConfig,
    drh_entries: &[PlatformReleaseHistoryEntry],
    launcher_entries: &[RepositoryRelease],
    pending_version: Option<&str>,
) {
    if ui.get_version_history_page() == 0 {
        // Asked for from Home, which may come before the list.
        let wanted = ui.get_wanted_drh_version();
        if !wanted.is_empty() && !drh_entries.is_empty() {
            if let Some(index) = drh_entries
                .iter()
                .position(|entry| entry.release.version == wanted.as_str())
            {
                ui.set_selected_drh_version_index(index as i32);
            }
            ui.set_wanted_drh_version(Default::default());
        }
        let Some(index) =
            normalize_selected_index(ui.get_selected_drh_version_index(), drh_entries.len())
        else {
            ui.set_selected_drh_version_index(-1);
            clear_selected_version_view(ui);
            return;
        };
        ui.set_selected_drh_version_index(index as i32);
        apply_selected_drh_version_view(
            ui,
            config,
            &drh_entries[index],
            pending_version,
            drh_entries,
        );
    } else {
        let Some(index) = normalize_selected_index(
            ui.get_selected_launcher_version_index(),
            launcher_entries.len(),
        ) else {
            ui.set_selected_launcher_version_index(-1);
            clear_selected_version_view(ui);
            return;
        };
        ui.set_selected_launcher_version_index(index as i32);
        apply_selected_launcher_version_view(ui, &launcher_entries[index], index);
    }
}

fn normalize_selected_index(current: i32, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if current < 0 || current as usize >= len {
        Some(0)
    } else {
        Some(current as usize)
    }
}

fn release_list_label(label: &str, count: usize) -> String {
    format!("{label} ({count})")
}

fn clear_selected_version_view(ui: &AppWindow) {
    ui.set_selected_version_title("No release selected".into());
    ui.set_selected_version_detail("".into());
    ui.set_selected_version_changelog_blocks(ModelRc::new(VecModel::from(markdown_blocks(
        "Select a release to read its changelog.",
    ))));
    ui.set_selected_version_release_enabled(false);
    ui.set_selected_version_action_text("Install selected version".into());
    ui.set_selected_version_action_enabled(false);
    ui.set_selected_version_replace_confirmation_visible(false);
    ui.set_selected_version_replace_confirmation_text("".into());
}

fn drh_version_entry_view(
    config: &LauncherConfig,
    entry: &PlatformReleaseHistoryEntry,
    latest: bool,
) -> VersionEntryView {
    let (status, status_kind) = drh_version_status(config, entry, latest);
    VersionEntryView {
        title: entry.release.version.clone().into(),
        detail: drh_version_entry_detail(entry).into(),
        status: status.into(),
        status_kind,
    }
}

fn launcher_version_entry_view(release: &RepositoryRelease, index: usize) -> VersionEntryView {
    let (status, status_kind) = launcher_version_status(release, index);
    VersionEntryView {
        title: release.version.clone().into(),
        detail: repository_release_detail(release).into(),
        status: status.into(),
        status_kind,
    }
}

fn apply_selected_drh_version_view(
    ui: &AppWindow,
    config: &LauncherConfig,
    entry: &PlatformReleaseHistoryEntry,
    pending_version: Option<&str>,
    drh_entries: &[PlatformReleaseHistoryEntry],
) {
    let (status, _) = drh_version_status(
        config,
        entry,
        drh_history_index(drh_entries, &entry.release.version)
            .is_some_and(|index| Some(index) == latest_drh_release_index(drh_entries)),
    );
    let (action_text, action_enabled, confirmation_visible) =
        selected_drh_version_action(config, entry, pending_version, version_action_blocker(ui));
    ui.set_selected_version_title(
        release_title(&entry.release.version, &entry.release.name).into(),
    );
    ui.set_selected_version_detail(selected_drh_version_detail(entry, &status).into());
    ui.set_selected_version_changelog_blocks(ModelRc::new(VecModel::from(markdown_blocks(
        release_changelog_body(&entry.release.body),
    ))));
    ui.set_selected_version_release_enabled(true);
    ui.set_selected_version_action_text(action_text.into());
    ui.set_selected_version_action_enabled(action_enabled);
    ui.set_selected_version_replace_confirmation_visible(confirmation_visible);
    ui.set_selected_version_replace_confirmation_text(if confirmation_visible {
        selected_drh_version_replace_confirmation_text(config, drh_entries, entry).into()
    } else {
        "".into()
    });
}

fn apply_selected_launcher_version_view(ui: &AppWindow, release: &RepositoryRelease, index: usize) {
    let (status, _) = launcher_version_status(release, index);

    ui.set_selected_version_title(release_title(&release.version, &release.name).into());
    ui.set_selected_version_detail(selected_repository_release_detail(release, &status).into());
    ui.set_selected_version_changelog_blocks(ModelRc::new(VecModel::from(markdown_blocks(
        release_changelog_body(&release.body),
    ))));
    ui.set_selected_version_release_enabled(true);
    ui.set_selected_version_action_text("Use Home update banner".into());
    ui.set_selected_version_action_enabled(false);
    ui.set_selected_version_replace_confirmation_visible(false);
    ui.set_selected_version_replace_confirmation_text("".into());
}

fn release_changelog_body(body: &str) -> &str {
    let mut offset = 0;
    for segment in body.split_inclusive('\n') {
        let line = segment.trim_end_matches('\n').trim_end_matches('\r');
        offset += segment.len();
        if is_changelog_heading(line) {
            return body[offset..].trim_start();
        }
    }

    body
}

fn is_changelog_heading(line: &str) -> bool {
    let line = line.trim_start();
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    let rest = rest.trim_start_matches('#').trim();
    rest.eq_ignore_ascii_case("changelog")
}

pub(crate) fn selected_drh_history_entry(
    ui: &AppWindow,
    drh_version_history: &Arc<Mutex<Vec<PlatformReleaseHistoryEntry>>>,
) -> Option<PlatformReleaseHistoryEntry> {
    let index = ui.get_selected_drh_version_index();
    if index < 0 {
        return None;
    }
    drh_version_history
        .lock()
        .expect("DRH version history lock poisoned")
        .get(index as usize)
        .cloned()
}

pub(crate) fn selected_history_blocked_update_version(
    latest_version: Option<&str>,
    selected_version: &str,
) -> Option<String> {
    latest_version
        .filter(|latest_version| latest_version.trim() != selected_version.trim())
        .map(ToOwned::to_owned)
}

pub(crate) fn latest_drh_release_version_for_update_block(
    latest_release: &Arc<Mutex<Option<PlatformRelease>>>,
    release_source: &ReleaseSource,
    previews: bool,
) -> Option<String> {
    let cached = latest_release
        .lock()
        .expect("latest release lock poisoned")
        .as_ref()
        .map(|release| release.version.clone());
    cached.or_else(|| {
        discover_latest_platform_release(release_source, Platform::current(), previews)
            .ok()
            .map(|release| release.version)
    })
}

pub(crate) fn selected_version_release_url(
    ui: &AppWindow,
    drh_version_history: &Arc<Mutex<Vec<PlatformReleaseHistoryEntry>>>,
    launcher_version_history: &Arc<Mutex<Vec<RepositoryRelease>>>,
) -> Option<String> {
    if ui.get_version_history_page() == 0 {
        selected_drh_history_entry(ui, drh_version_history).map(|entry| entry.release.html_url)
    } else {
        let index = ui.get_selected_launcher_version_index();
        if index < 0 {
            return None;
        }
        launcher_version_history
            .lock()
            .expect("launcher version history lock poisoned")
            .get(index as usize)
            .map(|release| release.html_url.clone())
    }
}

fn drh_version_entry_detail(entry: &PlatformReleaseHistoryEntry) -> String {
    let mut parts = vec![release_date(&entry.release)];
    parts.push(
        entry
            .platform_release
            .as_ref()
            .map(|release| bytes::format_bytes(release.asset.size))
            .unwrap_or_else(|| "N/A".to_string()),
    );
    parts.join(" · ")
}

fn selected_drh_version_detail(entry: &PlatformReleaseHistoryEntry, status: &str) -> String {
    let mut parts = selected_repository_release_detail_parts(&entry.release, status);
    match &entry.platform_release {
        Some(release) => {
            parts.push(format!("Asset: {}", release.asset.name));
            parts.push(format!("Size: {}", bytes::format_bytes(release.asset.size)));
            parts.push(release_manifest_detail(entry.manifest_available));
        }
        None if entry.manifest_available => {
            parts.push(
                "Package details will be loaded from the release manifest when installing."
                    .to_string(),
            );
        }
        None => {
            parts.push(format!(
                "Unavailable on {}: {}",
                Platform::current().id(),
                entry
                    .unsupported_reason
                    .as_deref()
                    .unwrap_or("no compatible package was found")
            ));
        }
    }
    parts.join("\n")
}

fn release_manifest_detail(manifest_available: bool) -> String {
    if manifest_available {
        "Release manifest: available".to_string()
    } else {
        "Release manifest: not available".to_string()
    }
}

fn repository_release_detail(release: &RepositoryRelease) -> String {
    let mut parts = vec![release_date(release)];
    parts.push(
        launcher_release_asset(release)
            .map(|asset| bytes::format_bytes(asset.size))
            .unwrap_or_else(|| "N/A".to_string()),
    );
    parts.join(" · ")
}

fn selected_repository_release_detail(release: &RepositoryRelease, status: &str) -> String {
    let mut parts = selected_repository_release_detail_parts(release, status);
    match launcher_release_asset(release) {
        Some(asset) => {
            parts.push(format!("Asset: {}", asset.name));
            parts.push(format!("Size: {}", bytes::format_bytes(asset.size)));
        }
        None => {
            parts.push(format!(
                "No package found for {}.",
                Platform::current().id()
            ));
        }
    }
    parts.join("\n")
}

fn selected_repository_release_detail_parts(
    release: &RepositoryRelease,
    status: &str,
) -> Vec<String> {
    let mut parts = vec![format!("Published: {}", release_date(release))];
    if !status.is_empty() {
        parts.push(format!("Status: {status}"));
    }
    parts
}

fn launcher_release_asset(release: &RepositoryRelease) -> Option<&RepositoryAsset> {
    let platform = Platform::current();
    release.assets.iter().find(|asset| {
        let name = asset.name.as_str();
        match platform {
            Platform::LinuxX64 => name.ends_with(".AppImage"),
            Platform::WindowsX64 => name.ends_with(".exe"),
            Platform::MacosUniversal => name.ends_with(".dmg"),
        }
    })
}

/// A version's status in the list, and what it says: the player has it,
/// it is newer than what they have, or nothing to point out. `latest`: the
/// latest release, which a preview listed above it is not.
fn drh_version_status(
    config: &LauncherConfig,
    entry: &PlatformReleaseHistoryEntry,
    latest: bool,
) -> (String, StatusKind) {
    let (status, kind) = if drh_version_installed(config, entry) {
        ("Installed", StatusKind::Owned)
    } else if entry.platform_release.is_none() && !entry.manifest_available {
        ("Unavailable", StatusKind::Neutral)
    } else if latest {
        ("Latest", StatusKind::Attention)
    } else if entry.release.prerelease {
        ("Preview", StatusKind::Neutral)
    } else {
        ("Older", StatusKind::Neutral)
    };
    (status.to_string(), kind)
}

/// The latest release in the list, newest first: its first one that is not
/// a preview.
fn latest_drh_release_index(entries: &[PlatformReleaseHistoryEntry]) -> Option<usize> {
    entries.iter().position(|entry| !entry.release.prerelease)
}

/// The player has this version: the active one, or the one kept to restore.
fn drh_version_installed(config: &LauncherConfig, entry: &PlatformReleaseHistoryEntry) -> bool {
    let version = entry.release.version.trim();
    installed_active_release_version(config).is_some_and(|installed| installed.trim() == version)
        || restore_previous_release_version(config)
            .is_some_and(|previous| previous.trim() == version)
}

/// This launcher is that release.
fn launcher_version_is_current(release: &RepositoryRelease) -> bool {
    normalized_version_tag(&release.version) == normalized_version_tag(env!("CARGO_PKG_VERSION"))
}

fn launcher_version_status(release: &RepositoryRelease, index: usize) -> (String, StatusKind) {
    let (status, kind) = if launcher_version_is_current(release) {
        ("Current", StatusKind::Owned)
    } else if index == 0 {
        ("Latest", StatusKind::Attention)
    } else if release.prerelease {
        ("Pre-release", StatusKind::Neutral)
    } else {
        ("Older", StatusKind::Neutral)
    };
    (status.to_string(), kind)
}

fn selected_drh_version_action(
    config: &LauncherConfig,
    entry: &PlatformReleaseHistoryEntry,
    pending_version: Option<&str>,
    blocker: Option<&str>,
) -> (String, bool, bool) {
    if entry.platform_release.is_none() && !entry.manifest_available {
        return ("Unavailable".to_string(), false, false);
    }

    let version = entry.release.version.as_str();
    match installed_active_release_version(config) {
        Some(installed) if installed.trim() == version.trim() => {
            ("Installed".to_string(), false, false)
        }
        _ if restore_previous_release_version(config)
            .as_deref()
            .is_some_and(|previous| previous.trim() == version.trim()) =>
        {
            ("Use Restore".to_string(), false, false)
        }
        _ if let Some(blocker) = blocker => (blocker.to_string(), false, false),
        Some(_) if pending_version == Some(version) => (format!("Install {version}"), true, true),
        Some(_) => (format!("Install {version}"), true, false),
        None => (format!("Install {version}"), true, false),
    }
}

fn drh_history_index(entries: &[PlatformReleaseHistoryEntry], version: &str) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry.release.version.trim() == version.trim())
}

pub(crate) fn preserve_previous_slot_on_install(
    entries: &[PlatformReleaseHistoryEntry],
    config: &LauncherConfig,
    target_version: &str,
) -> bool {
    let Some(active) = installed_active_release_version(config) else {
        return false;
    };
    let Some(previous) = restore_previous_release_version(config) else {
        return false;
    };
    preserve_previous_slot_on_install_versions(
        entries,
        &active,
        &previous,
        target_version,
        config.drh_previews,
    )
}

pub(crate) fn preserve_previous_slot_on_install_versions(
    entries: &[PlatformReleaseHistoryEntry],
    active_version: &str,
    previous_version: &str,
    target_version: &str,
    previews: bool,
) -> bool {
    if target_version.trim() == active_version.trim()
        || target_version.trim() == previous_version.trim()
    {
        return false;
    }
    if preview::keeps_previous(active_version, previous_version, target_version, previews) {
        return true;
    }

    let Some(active_idx) = drh_history_index(entries, active_version) else {
        return false;
    };
    let Some(previous_idx) = drh_history_index(entries, previous_version) else {
        return false;
    };
    let Some(target_idx) = drh_history_index(entries, target_version) else {
        return false;
    };

    if previous_idx >= active_idx {
        return false;
    }

    target_idx > active_idx || (target_idx < active_idx && target_idx > previous_idx)
}

fn selected_drh_version_replace_confirmation_text(
    config: &LauncherConfig,
    entries: &[PlatformReleaseHistoryEntry],
    entry: &PlatformReleaseHistoryEntry,
) -> String {
    let target = entry.release.version.as_str();
    let active = installed_active_release_version(config).unwrap_or_else(|| "unknown".to_string());
    let previous = restore_previous_release_version(config);
    let preserve_previous = preserve_previous_slot_on_install(entries, config, target);

    let mut message = format!("Installing {target} will replace {active} (current).");

    if preserve_previous {
        if let Some(previous) = &previous {
            message.push_str(&format!(
                "\n{previous} will remain on disk as the Restore version."
            ));
        }
        message.push_str(&format!("\n{active} will be removed from disk."));
    } else {
        message.push_str(&format!(
            "\n{active} will remain on disk as the Restore version."
        ));
        if let Some(previous) = previous {
            message.push_str(&format!(
                "\n{previous} (Restore) will be removed from disk."
            ));
        }
    }

    message.push_str(
        "\n\nOlder releases may no longer connect properly, may miss features or may be unstable.",
    );
    message
}

fn version_action_blocker(ui: &AppWindow) -> Option<&'static str> {
    let install_action = ui.get_install_action_text();
    if install_action == InstallState::Updating.primary_action() {
        Some("Installing...")
    } else if install_action == InstallState::Playing.primary_action() {
        Some("Stop DRH first")
    } else {
        None
    }
}

fn release_title(version: &str, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name == version || name.contains(version) {
        if name.is_empty() {
            version.to_string()
        } else {
            name.to_string()
        }
    } else {
        format!("{version} - {name}")
    }
}

fn release_date(release: &RepositoryRelease) -> String {
    release
        .published_at
        .as_deref()
        .filter(|published_at| published_at.len() >= 10)
        .map(|published_at| published_at[..10].to_string())
        .or_else(|| release.published_at.clone())
        .unwrap_or_else(|| "unknown date".to_string())
}

fn normalized_version_tag(version: &str) -> &str {
    version.trim().trim_start_matches('v')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_releases::{ReleaseAsset, ReleaseMetadataSource};
    use crate::install_metadata::{InstalledRelease, InstalledState};
    use tempfile::tempdir;

    #[test]
    fn historical_install_blocks_latest_loaded_release() {
        assert_eq!(
            selected_history_blocked_update_version(Some("V10"), "V7"),
            Some("V10".to_string())
        );
        assert_eq!(
            selected_history_blocked_update_version(Some("V10"), "V10"),
            None
        );
        assert_eq!(selected_history_blocked_update_version(None, "V7"), None);
    }

    #[test]
    fn marks_active_and_previous_history_versions_as_installed() {
        let temp = tempdir().unwrap();
        InstalledState {
            active: test_installed_release("V7"),
            previous: Some(test_installed_release("V10")),
            blocked_update_version: Some("V10".to_string()),
        }
        .save(temp.path())
        .unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            ..LauncherConfig::default()
        };
        let active_entry = test_history_entry("V7");
        let previous_entry = test_history_entry("V10");

        assert_eq!(
            drh_version_status(&config, &active_entry, false),
            ("Installed".to_string(), StatusKind::Owned)
        );
        assert_eq!(
            drh_version_status(&config, &previous_entry, true),
            ("Installed".to_string(), StatusKind::Owned)
        );
        assert_eq!(
            selected_drh_version_action(&config, &active_entry, None, None),
            ("Installed".to_string(), false, false)
        );
        assert_eq!(
            selected_drh_version_action(&config, &previous_entry, None, None),
            ("Use Restore".to_string(), false, false)
        );
    }

    #[test]
    fn preserves_previous_slot_after_restore_when_installing_between_versions() {
        let entries = vec![
            test_history_entry("V10"),
            test_history_entry("V9"),
            test_history_entry("V8"),
            test_history_entry("V7"),
        ];

        assert!(preserve_previous_slot_on_install_versions(
            &entries, "V8", "V10", "V9", false
        ));
        assert!(preserve_previous_slot_on_install_versions(
            &entries, "V8", "V10", "V7", false
        ));
        assert!(!preserve_previous_slot_on_install_versions(
            &entries, "V10", "V9", "V8", false
        ));
        assert!(!preserve_previous_slot_on_install_versions(
            &entries, "V8", "V10", "V10", false
        ));
    }

    #[test]
    fn keeps_the_release_to_restore_from_one_preview_to_the_next() {
        let entries = vec![
            test_history_entry("V21-preview.2"),
            test_history_entry("V21-preview.1"),
            test_history_entry("V20"),
        ];

        assert!(preserve_previous_slot_on_install_versions(
            &entries,
            "V21-preview.1",
            "V20",
            "V21-preview.2",
            false
        ));
        assert!(!preserve_previous_slot_on_install_versions(
            &entries,
            "V20",
            "V19",
            "V21-preview.1",
            false
        ));

        // Leaving the preview for an older release with previews off: the
        // preview goes, not the release kept to restore.
        let entries = vec![
            test_history_entry("V21-preview.2"),
            test_history_entry("V20"),
            test_history_entry("V19"),
            test_history_entry("V18"),
        ];
        assert!(preserve_previous_slot_on_install_versions(
            &entries,
            "V21-preview.2",
            "V20",
            "V18",
            false
        ));
        // With previews on, Update goes back to the preview: it stays.
        assert!(!preserve_previous_slot_on_install_versions(
            &entries,
            "V21-preview.2",
            "V20",
            "V18",
            true
        ));
    }

    #[test]
    fn marks_previews_and_the_latest_release_below_them() {
        let mut preview = test_history_entry("V21-preview.1");
        preview.release.prerelease = true;
        let entries = vec![preview.clone(), test_history_entry("V20")];
        let temp = tempdir().unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            ..LauncherConfig::default()
        };

        assert_eq!(latest_drh_release_index(&entries), Some(1));
        assert_eq!(
            drh_version_status(&config, &preview, false),
            ("Preview".to_string(), StatusKind::Neutral)
        );
        assert_eq!(
            drh_version_status(&config, &entries[1], true),
            ("Latest".to_string(), StatusKind::Attention)
        );
    }

    #[test]
    fn replace_confirmation_mentions_current_as_restore_fallback() {
        let temp = tempdir().unwrap();
        InstalledState {
            active: test_installed_release("V10"),
            previous: None,
            blocked_update_version: None,
        }
        .save(temp.path())
        .unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().to_path_buf()),
            ..LauncherConfig::default()
        };
        let entries = vec![test_history_entry("V10"), test_history_entry("V9")];
        let entry = test_history_entry("V9");

        let message = selected_drh_version_replace_confirmation_text(&config, &entries, &entry);

        assert!(message.contains("Installing V9 will replace V10 (current)."));
        assert!(message.contains("V10 will remain on disk as the Restore version."));
    }

    #[test]
    fn release_changelog_skips_download_section() {
        let body =
            "# Download DRH Launcher\n\n- Linux: appimage\n\n## Changelog\n\n- Fixed stuff\n";

        let changelog = release_changelog_body(body);

        assert_eq!(changelog, "- Fixed stuff\n");
    }

    #[test]
    fn release_changelog_handles_crlf_without_offset_drift() {
        let body = "# Download DRH Launcher\r\n\r\n**Need help? [Read the README](https://example.test/readme).**\r\n\r\n## Changelog\r\n\r\n- Fixed stuff\r\n";

        let changelog = release_changelog_body(body);

        assert_eq!(changelog, "- Fixed stuff\r\n");
    }

    #[test]
    fn release_changelog_keeps_body_without_changelog_heading() {
        let body = "- Fixed stuff\n";

        let changelog = release_changelog_body(body);

        assert_eq!(changelog, body);
    }

    #[test]
    fn drh_release_changelog_skips_installation_section() {
        let body = "# Download Dungeon Rampage Haxe\n\nInstall, update, configure...\n\n## Changelog\n\n- Added launch options\n";

        let changelog = release_changelog_body(body);

        assert_eq!(changelog, "- Added launch options\n");
    }

    #[test]
    fn unavailable_drh_release_list_detail_uses_na_size() {
        let mut entry = test_history_entry("V5");
        entry.platform_release = None;
        entry.manifest_available = false;
        entry.unsupported_reason = Some("missing package".to_string());

        assert_eq!(drh_version_entry_detail(&entry), "2026-01-01 · N/A");
    }

    #[test]
    fn launcher_release_detail_uses_current_platform_asset() {
        let expected_asset_name = current_platform_launcher_asset_name("v0.2.0");
        let release = test_repository_release(
            "v0.2.0",
            vec![
                RepositoryAsset {
                    name: "latest.json".to_string(),
                    size: 100,
                },
                RepositoryAsset {
                    name: expected_asset_name.clone(),
                    size: 2048,
                },
            ],
        );

        assert_eq!(repository_release_detail(&release), "2026-01-01 · 2.0 KiB");
        let detail = selected_repository_release_detail(&release, "Latest");
        assert!(detail.contains(&format!("Asset: {expected_asset_name}")));
        assert!(detail.contains("Size: 2.0 KiB"));
    }

    #[test]
    fn launcher_release_without_current_platform_asset_uses_na_size() {
        let release = test_repository_release(
            "v0.2.0",
            vec![
                RepositoryAsset {
                    name: "latest.json".to_string(),
                    size: 100,
                },
                RepositoryAsset {
                    name: "SHA256SUMS".to_string(),
                    size: 200,
                },
            ],
        );

        assert_eq!(repository_release_detail(&release), "2026-01-01 · N/A");
        assert!(
            selected_repository_release_detail(&release, "Latest").contains(&format!(
                "No package found for {}.",
                Platform::current().id()
            ))
        );
    }

    fn current_platform_launcher_asset_name(version: &str) -> String {
        match Platform::current() {
            Platform::LinuxX64 => format!("DRH-Launcher_{version}_x86_64.AppImage"),
            Platform::WindowsX64 => format!("DRH-Launcher_{version}_x64-setup.exe"),
            Platform::MacosUniversal => format!("DRH-Launcher_{version}_universal.dmg"),
        }
    }

    fn test_repository_release(version: &str, assets: Vec<RepositoryAsset>) -> RepositoryRelease {
        RepositoryRelease {
            version: version.to_string(),
            name: format!("DRH Launcher {version}"),
            html_url: format!("https://example.test/{version}"),
            body: format!("Changelog for {version}"),
            published_at: Some("2026-01-01T00:00:00Z".to_string()),
            prerelease: false,
            assets,
        }
    }

    fn test_history_entry(version: &str) -> PlatformReleaseHistoryEntry {
        PlatformReleaseHistoryEntry {
            release: RepositoryRelease {
                version: version.to_string(),
                name: format!("Dungeon Rampage Haxe {version}"),
                html_url: format!("https://example.test/{version}"),
                body: format!("Changelog for {version}"),
                published_at: Some("2026-01-01T00:00:00Z".to_string()),
                prerelease: false,
                assets: Vec::new(),
            },
            platform_release: Some(test_release(version)),
            manifest_available: false,
            unsupported_reason: None,
        }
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

    fn test_installed_release(version: &str) -> InstalledRelease {
        InstalledRelease {
            version: version.to_string(),
            platform: "linux-x64".to_string(),
            source: "Tutez64/DRHL-Release-Fixtures".to_string(),
            release_url: format!("https://example.test/{version}"),
            archive: format!("archive-{version}.tar.gz"),
            archive_sha256: "abc123".to_string(),
            archive_size: 123,
            installed_at: "unix:0".to_string(),
            launch_options: None,
            steam_buildid: None,
        }
    }
}
