use directories::ProjectDirs;
use std::env;
use std::path::PathBuf;
use std::path::{Component, Path};

pub fn config_file() -> PathBuf {
    project_dirs()
        .map(|dirs| dirs.config_dir().join("config.json"))
        .unwrap_or_else(|| PathBuf::from("config.json"))
}

pub fn default_install_dir() -> PathBuf {
    if let Some(dirs) = project_dirs() {
        return dirs.data_local_dir().to_path_buf();
    }

    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("drh-launcher")
}

pub fn downloads_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("downloads")
}

pub fn download_cache_index_file(install_dir: &std::path::Path) -> PathBuf {
    downloads_dir(install_dir).join("cache.txt")
}

pub fn staging_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("staging")
}

pub fn data_dir(install_dir: &std::path::Path) -> PathBuf {
    install_dir.join("data")
}

pub fn logs_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("logs")
}

pub fn launcher_log_file(install_dir: &std::path::Path) -> PathBuf {
    logs_dir(install_dir).join("launcher.log")
}

pub fn game_logs_dir(install_dir: &std::path::Path) -> PathBuf {
    logs_dir(install_dir).join("game")
}

pub fn game_root_dir(install_dir: &std::path::Path) -> PathBuf {
    install_dir.join("Dungeon Rampage Haxe")
}

pub fn game_dir(install_dir: &std::path::Path) -> PathBuf {
    game_root_dir(install_dir).join("current")
}

pub fn previous_game_dir(install_dir: &std::path::Path) -> PathBuf {
    game_root_dir(install_dir).join("previous")
}

pub fn installed_metadata_file(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("installed.json")
}

/// The mods folder the launcher manages and passes to the game.
pub fn mods_dir(install_dir: &std::path::Path) -> PathBuf {
    install_dir.join("mods")
}

/// How each mod in `mods/` got there.
pub fn mods_state_file(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mods.json")
}

/// The last mod index fetched, for the Mods page offline.
pub fn mod_index_cache_file(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mod-index.json")
}

/// The catalog's mods the user has had listed, for the Mods page to mark
/// those added since.
pub fn mod_catalog_seen_file(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mod-catalog-seen.json")
}

/// What the sidebar's badge had to show when the Mods page was last open,
/// for it to show only what came since.
pub fn mods_noticed_file(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mods-noticed.json")
}

/// Mod versions downloaded before they replace the installed ones.
pub fn mod_staging_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mod-staging")
}

/// Indexed mod versions `--run-mod` installs, one folder each.
pub fn mod_cache_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("mod-cache")
}

/// The mods folder `--run-mod` composes and passes to the game.
pub fn run_mod_dir(install_dir: &std::path::Path) -> PathBuf {
    data_dir(install_dir).join("run-mod")
}

pub fn safe_file_name<'a>(name: &'a str, description: &str) -> Result<&'a str, String> {
    if name.is_empty() {
        return Err(format!("{description} is empty"));
    }
    if name == "." || name == ".." {
        return Err(format!("{description} is not a file name: {name}"));
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') {
        return Err(format!("{description} is not a file name: {name}"));
    }

    let path = Path::new(name);
    if path.is_absolute()
        || !path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(format!("{description} is not a file name: {name}"));
    }

    Ok(name)
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("io.github", "Tutez", "DRH Launcher")
}
