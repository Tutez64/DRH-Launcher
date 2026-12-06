use crate::config::{FrameRateMode, FrameRatePreference, LaunchArgumentsMode, LauncherConfig};
use crate::install_state::InstallState;
use crate::release_manifest::{ManifestFrameRate, ManifestLaunchOptions};
use crate::{AppWindow, LaunchOptionView, game_install, game_launch, install_metadata};
use slint::{Model, ModelRc, VecModel};

const NO_INSTALLED_LAUNCH_OPTIONS_TEXT: &str =
    "Install DRH from the Home screen first to load and edit its launch options.";
const NO_KNOWN_LAUNCH_OPTIONS_TEXT: &str =
    "No known launch options loaded from the release manifest.";
const FRAME_RATE_IN_GAME_TEXT: &str = "This DRH version sets its frame rate in the game's options, under Display, as the official game does since its 1.0 update.";

pub(crate) fn refresh_launch_options_view(
    ui: &AppWindow,
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
    save_text: &str,
) {
    let (view_options, custom_game_args) = launch_options_view_state(config, launch_options);
    let launch_options_state = launch_options_state(&view_options);
    let frame_rate = frame_rate_view_state(config, launch_options);

    ui.set_saved_pre_launch_command(config.pre_launch_command.clone().into());
    ui.set_saved_frame_rate_mode(frame_rate.mode.ui_index());
    ui.set_saved_game_frame_rate(frame_rate.value.to_string().into());
    ui.set_saved_launch_arguments_mode(config.launch_arguments_mode.ui_index());
    ui.set_saved_custom_game_args(custom_game_args.clone().into());
    ui.set_saved_launch_options_state(launch_options_state.clone().into());

    ui.set_pre_launch_command(config.pre_launch_command.clone().into());
    ui.set_pre_launch_command_error("".into());
    apply_frame_rate_to_view(ui, &frame_rate);
    ui.set_game_frame_rate_error("".into());
    ui.set_launch_arguments_mode(config.launch_arguments_mode.ui_index());
    ui.set_custom_game_args(custom_game_args.into());
    ui.set_launch_options_save_text(save_text.into());
    ui.set_launch_argument_controls_visible(frame_rate.controls_visible);
    ui.set_launch_argument_modes_enabled(has_known_launch_arguments(launch_options));
    ui.set_launch_options_empty_text(empty_launch_options_text(config, launch_options).into());
    apply_launch_options_to_view(ui, view_options, ui.get_custom_game_args().to_string());
}

fn has_known_launch_arguments(launch_options: Option<&ManifestLaunchOptions>) -> bool {
    launch_options.is_some_and(|options| !options.game_arguments.is_empty())
}

struct FrameRateViewState {
    controls_visible: bool,
    supported: bool,
    in_game: bool,
    mode: FrameRateMode,
    value: u32,
    preset_index: f32,
    presets: Vec<u32>,
    notice: String,
}

pub(crate) fn load_installed_launch_options(
    config: &LauncherConfig,
) -> Option<ManifestLaunchOptions> {
    let state = install_metadata::InstalledState::load(&config.effective_install_dir()).ok()?;
    state.active.launch_options
}

fn frame_rate_view_state(
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
) -> FrameRateViewState {
    let controls_visible = game_install::inspect_install(Some(&config.effective_install_dir()))
        .state
        != InstallState::NotInstalled;
    if !controls_visible {
        return FrameRateViewState {
            controls_visible: false,
            supported: false,
            in_game: false,
            mode: FrameRateMode::Auto,
            value: 0,
            preset_index: 0.5,
            presets: Vec::new(),
            notice: "Install DRH from the Home screen first to configure its frame rate."
                .to_string(),
        };
    }
    if launch_options.is_some_and(|options| options.frame_rate_in_game) {
        return FrameRateViewState {
            controls_visible: true,
            supported: false,
            in_game: true,
            mode: FrameRateMode::Auto,
            value: 0,
            preset_index: 0.5,
            presets: Vec::new(),
            notice: FRAME_RATE_IN_GAME_TEXT.to_string(),
        };
    }
    let Some(definition) = launch_options.and_then(|options| options.frame_rate.as_ref()) else {
        return FrameRateViewState {
            controls_visible: true,
            supported: false,
            in_game: false,
            mode: FrameRateMode::Auto,
            value: 0,
            preset_index: 0.5,
            presets: Vec::new(),
            notice: "This DRH version does not support configurable frame rates. It will use its built-in frame rate.".to_string(),
        };
    };

    let presets = definition.preset_values();
    let saved_value = config.frame_rate.value.unwrap_or(definition.auto.fallback);
    let (mode, value) = match config.frame_rate.mode {
        FrameRateMode::Auto => (FrameRateMode::Auto, definition.auto.fallback),
        FrameRateMode::Preset if presets.contains(&saved_value) => {
            (FrameRateMode::Preset, saved_value)
        }
        FrameRateMode::Preset | FrameRateMode::Custom
            if (definition.custom_min..=definition.custom_max).contains(&saved_value) =>
        {
            (FrameRateMode::Custom, saved_value)
        }
        FrameRateMode::Preset | FrameRateMode::Custom => {
            (FrameRateMode::Auto, definition.auto.fallback)
        }
    };
    let preset_index = presets
        .iter()
        .position(|preset| *preset == value)
        .or_else(|| {
            presets
                .iter()
                .position(|preset| *preset == definition.auto.fallback)
        })
        .unwrap_or(0) as f32;

    FrameRateViewState {
        controls_visible,
        supported: true,
        in_game: false,
        mode,
        value,
        preset_index,
        presets,
        notice: frame_rate_notice(mode, definition),
    }
}

fn frame_rate_notice(mode: FrameRateMode, definition: &ManifestFrameRate) -> String {
    match mode {
        FrameRateMode::Auto => "DRH will choose a frame rate at startup based on the primary display. The selected value is therefore not shown in the Launcher.".to_string(),
        FrameRateMode::Preset => format!(
            "Choose a fixed frame rate in {} FPS increments. The best value depends on your display and system performance.",
            definition.auto.step
        ),
        FrameRateMode::Custom => format!(
            "Custom values can reduce performance or affect gameplay. Accepted range: {} to {} FPS; standard presets: {} to {} FPS.",
            definition.custom_min,
            definition.custom_max,
            definition.auto.step,
            definition.auto.maximum
        ),
    }
}

fn apply_frame_rate_to_view(ui: &AppWindow, state: &FrameRateViewState) {
    ui.set_frame_rate_controls_visible(state.controls_visible);
    ui.set_frame_rate_supported(state.supported);
    ui.set_frame_rate_in_game(state.in_game);
    ui.set_frame_rate_mode(state.mode.ui_index());
    ui.set_game_frame_rate(state.value.to_string().into());
    ui.set_frame_rate_preset_index(state.preset_index);
    ui.set_frame_rate_preset_maximum(state.presets.len().saturating_sub(1).max(1) as f32);
    ui.set_frame_rate_presets(ModelRc::new(VecModel::from(
        state
            .presets
            .iter()
            .map(|value| *value as i32)
            .collect::<Vec<_>>(),
    )));
    ui.set_frame_rate_notice(state.notice.clone().into());
}

pub(crate) fn apply_frame_rate_mode_to_view(
    ui: &AppWindow,
    launch_options: Option<&ManifestLaunchOptions>,
    mode: FrameRateMode,
) {
    let Some(definition) = launch_options.and_then(|options| options.frame_rate.as_ref()) else {
        return;
    };
    let presets = definition.preset_values();
    let current = ui.get_game_frame_rate().trim().parse::<u32>().ok();
    let value = match mode {
        FrameRateMode::Auto => definition.auto.fallback,
        FrameRateMode::Preset => current
            .filter(|value| presets.contains(value))
            .unwrap_or(definition.auto.fallback),
        FrameRateMode::Custom => current.unwrap_or(definition.auto.fallback),
    };
    let preset_index = presets
        .iter()
        .position(|preset| *preset == value)
        .or_else(|| {
            presets
                .iter()
                .position(|preset| *preset == definition.auto.fallback)
        })
        .unwrap_or(0);

    ui.set_frame_rate_mode(mode.ui_index());
    ui.set_game_frame_rate(value.to_string().into());
    ui.set_frame_rate_preset_index(preset_index as f32);
    ui.set_frame_rate_notice(frame_rate_notice(mode, definition).into());
}

pub(crate) fn apply_frame_rate_preset_to_view(
    ui: &AppWindow,
    launch_options: Option<&ManifestLaunchOptions>,
    index: usize,
) {
    let Some(definition) = launch_options.and_then(|options| options.frame_rate.as_ref()) else {
        return;
    };
    let Some(value) = definition.preset_values().get(index).copied() else {
        return;
    };

    ui.set_frame_rate_mode(FrameRateMode::Preset.ui_index());
    ui.set_frame_rate_preset_index(index as f32);
    ui.set_game_frame_rate(value.to_string().into());
    ui.set_frame_rate_notice(frame_rate_notice(FrameRateMode::Preset, definition).into());
}

pub(crate) fn frame_rate_preference_from_view(
    ui: &AppWindow,
    launch_options: Option<&ManifestLaunchOptions>,
) -> Result<Option<FrameRatePreference>, String> {
    let Some(definition) = launch_options.and_then(|options| options.frame_rate.as_ref()) else {
        return Ok(None);
    };
    let mode = FrameRateMode::from_ui_index(ui.get_frame_rate_mode());
    if mode == FrameRateMode::Auto {
        return Ok(Some(FrameRatePreference::default()));
    }

    let value = ui
        .get_game_frame_rate()
        .trim()
        .parse::<u32>()
        .map_err(|_| {
            format!(
                "Use a whole number between {} and {}.",
                definition.custom_min, definition.custom_max
            )
        })?;
    if !(definition.custom_min..=definition.custom_max).contains(&value) {
        return Err(format!(
            "Use a whole number between {} and {}.",
            definition.custom_min, definition.custom_max
        ));
    }
    if mode == FrameRateMode::Preset && !definition.preset_values().contains(&value) {
        return Err("Select one of the frame-rate presets from the slider.".to_string());
    }

    Ok(Some(FrameRatePreference {
        mode,
        value: Some(value),
    }))
}

fn launch_options_view_state(
    config: &LauncherConfig,
    manifest_options: Option<&ManifestLaunchOptions>,
) -> (Vec<LaunchOptionView>, String) {
    let Some(manifest_options) = manifest_options else {
        return (Vec::new(), config.game_args.join(" "));
    };

    let (values, extra_args) = match config.launch_arguments_mode {
        LaunchArgumentsMode::GameDefaults => (
            manifest_options
                .game_arguments
                .iter()
                .map(|argument| argument.default)
                .collect(),
            config.game_args.clone(),
        ),
        LaunchArgumentsMode::Recommended => (
            manifest_options
                .game_arguments
                .iter()
                .map(|argument| argument.recommended.unwrap_or(argument.default))
                .collect(),
            config.game_args.clone(),
        ),
        LaunchArgumentsMode::Custom => parse_known_game_args(
            manifest_options,
            &config.game_args,
            default_launch_option_values(manifest_options),
        ),
    };

    (
        manifest_options
            .game_arguments
            .iter()
            .zip(values)
            .map(|(argument, checked)| LaunchOptionView {
                name: argument.name.clone().into(),
                flag: argument.flag.clone().into(),
                checked,
                in_game: argument.in_game,
            })
            .collect(),
        quote_args_for_display(&extra_args),
    )
}

pub(crate) fn apply_launch_arguments_mode_to_view(
    ui: &AppWindow,
    config: &LauncherConfig,
    manifest_options: Option<&ManifestLaunchOptions>,
    mode: LaunchArgumentsMode,
    extra_args: String,
) {
    ui.set_launch_arguments_mode(mode.ui_index());

    if matches!(mode, LaunchArgumentsMode::Custom) {
        return;
    }

    let preview_config = LauncherConfig {
        launch_arguments_mode: mode,
        game_args: config.game_args.clone(),
        ..config.clone()
    };
    let (options, _) = launch_options_view_state(&preview_config, manifest_options);
    apply_launch_options_to_view(ui, options, extra_args);
}

pub(crate) fn apply_launch_options_to_view(
    ui: &AppWindow,
    options: Vec<LaunchOptionView>,
    extra_args: String,
) {
    let state = launch_options_state(&options);
    ui.set_launch_options(ModelRc::new(VecModel::from(options)));
    ui.set_launch_options_state(state.into());
    ui.set_custom_game_args(extra_args.into());
}

pub(crate) fn launch_options_from_model(ui: &AppWindow) -> Vec<LaunchOptionView> {
    let model = ui.get_launch_options();
    (0..model.row_count())
        .filter_map(|index| model.row_data(index))
        .collect()
}

fn launch_options_state(options: &[LaunchOptionView]) -> String {
    options
        .iter()
        .map(|option| if option.checked { '1' } else { '0' })
        .collect()
}

pub(crate) fn launch_options_game_args(
    ui: &AppWindow,
    manifest_options: Option<&ManifestLaunchOptions>,
) -> Result<Vec<String>, String> {
    let mut args = if LaunchArgumentsMode::from_ui_index(ui.get_launch_arguments_mode())
        == LaunchArgumentsMode::Custom
    {
        known_launch_options_game_args(ui, manifest_options)
    } else {
        Vec::new()
    };
    let extra_args = game_launch::parse_command_line(ui.get_custom_game_args().trim())
        .map_err(|error| format!("Could not parse extra arguments: {error}"))?;
    if let Some(frame_rate) = manifest_options.and_then(|options| options.frame_rate.as_ref())
        && contains_controlled_argument(&extra_args, &frame_rate.flag)
    {
        return Err(format!(
            "Remove {} from Extra arguments and use the Frame rate control instead.",
            frame_rate.flag
        ));
    }
    args.extend(extra_args);
    Ok(args)
}

pub(crate) fn launch_options_saved_message(
    previous: &LauncherConfig,
    current: &LauncherConfig,
    manifest_options: Option<&ManifestLaunchOptions>,
) -> String {
    let mut changes = Vec::new();

    let previous_frame_rate = frame_rate_preference_label(&previous.frame_rate);
    let current_frame_rate = frame_rate_preference_label(&current.frame_rate);
    if previous_frame_rate != current_frame_rate {
        changes.push(format!(
            "frame rate: {previous_frame_rate} -> {current_frame_rate}"
        ));
    }

    if previous.pre_launch_command != current.pre_launch_command {
        changes.push(format!(
            "pre-launch command: {} -> {}",
            log_value(&previous.pre_launch_command),
            log_value(&current.pre_launch_command)
        ));
    }

    if previous.launch_arguments_mode != current.launch_arguments_mode {
        changes.push(format!(
            "argument mode: {} -> {}",
            launch_arguments_mode_label(previous.launch_arguments_mode),
            launch_arguments_mode_label(current.launch_arguments_mode)
        ));
    }

    let (previous_options, previous_extra_args) =
        launch_options_view_state(previous, manifest_options);
    let (current_options, current_extra_args) =
        launch_options_view_state(current, manifest_options);
    for (previous_option, current_option) in previous_options.iter().zip(&current_options) {
        if previous_option.checked != current_option.checked {
            changes.push(format!(
                "{}: {} -> {}",
                current_option.flag,
                enabled_label(previous_option.checked),
                enabled_label(current_option.checked)
            ));
        }
    }
    if previous_extra_args != current_extra_args {
        changes.push(format!(
            "extra arguments: {} -> {}",
            log_value(&previous_extra_args),
            log_value(&current_extra_args)
        ));
    }

    if changes.is_empty() {
        "Launch options saved: no changes.".to_string()
    } else {
        format!("Launch options saved: {}.", changes.join("; "))
    }
}

fn frame_rate_preference_label(preference: &FrameRatePreference) -> String {
    match preference.mode {
        FrameRateMode::Auto => "Auto".to_string(),
        FrameRateMode::Preset => frame_rate_value_label("Preset", preference.value),
        FrameRateMode::Custom => frame_rate_value_label("Custom", preference.value),
    }
}

fn frame_rate_value_label(mode: &str, value: Option<u32>) -> String {
    value
        .map(|value| format!("{mode} ({value} FPS)"))
        .unwrap_or_else(|| format!("{mode} (unset)"))
}

fn launch_arguments_mode_label(mode: LaunchArgumentsMode) -> &'static str {
    match mode {
        LaunchArgumentsMode::GameDefaults => "Game defaults",
        LaunchArgumentsMode::Recommended => "DRHL recommended",
        LaunchArgumentsMode::Custom => "Custom",
    }
}

fn enabled_label(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

fn log_value(value: &str) -> String {
    if value.is_empty() {
        "<none>".to_string()
    } else {
        format!("{value:?}")
    }
}

fn contains_controlled_argument(args: &[String], flag: &str) -> bool {
    let assignment_prefix = format!("{flag}=");
    args.iter()
        .any(|argument| argument == flag || argument.starts_with(&assignment_prefix))
}

fn known_launch_options_game_args(
    ui: &AppWindow,
    manifest_options: Option<&ManifestLaunchOptions>,
) -> Vec<String> {
    let Some(manifest_options) = manifest_options else {
        return Vec::new();
    };

    launch_options_from_model(ui)
        .into_iter()
        .zip(manifest_options.game_arguments.iter())
        .flat_map(|(option, argument)| {
            if option.checked == argument.default {
                Vec::new()
            } else {
                vec![argument.flag.clone(), option.checked.to_string()]
            }
        })
        .collect()
}

fn empty_launch_options_text(
    config: &LauncherConfig,
    launch_options: Option<&ManifestLaunchOptions>,
) -> &'static str {
    if launch_options.is_some() {
        return NO_KNOWN_LAUNCH_OPTIONS_TEXT;
    }

    let status = game_install::inspect_install(Some(&config.effective_install_dir()));
    if status.state == InstallState::NotInstalled {
        NO_INSTALLED_LAUNCH_OPTIONS_TEXT
    } else {
        NO_KNOWN_LAUNCH_OPTIONS_TEXT
    }
}

fn default_launch_option_values(launch_options: &ManifestLaunchOptions) -> Vec<bool> {
    launch_options
        .game_arguments
        .iter()
        .map(|argument| argument.default)
        .collect()
}

fn parse_known_game_args(
    launch_options: &ManifestLaunchOptions,
    args: &[String],
    mut values: Vec<bool>,
) -> (Vec<bool>, Vec<String>) {
    let mut extra_args = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        let Some(option_index) = launch_options
            .game_arguments
            .iter()
            .position(|option| option.flag == *arg)
        else {
            extra_args.push(arg.clone());
            index += 1;
            continue;
        };

        let mut value = true;
        if let Some(next) = args.get(index + 1) {
            match next.to_ascii_lowercase().as_str() {
                "true" => {
                    value = true;
                    index += 1;
                }
                "false" => {
                    value = false;
                    index += 1;
                }
                _ => {}
            }
        }

        values[option_index] = value;
        index += 1;
    }

    (values, extra_args)
}

fn quote_args_for_display(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_arg_for_display(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Writes `arg` back the way `game_launch::parse_command_line` reads it.
fn quote_arg_for_display(arg: &str) -> String {
    quote_arg_for_display_for(arg, cfg!(windows))
}

fn quote_arg_for_display_for(arg: &str, windows: bool) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }

    let quoted = arg.contains(['"', '\'']) || arg.chars().any(char::is_whitespace);
    if !windows {
        if !quoted && !arg.contains('\\') {
            return arg.to_string();
        }
        return format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""));
    }

    if !quoted {
        return arg.to_string();
    }
    // Only backslashes before a quote, or before the closing one, are doubled.
    let mut text = String::from("\"");
    let mut run = 0;
    for ch in arg.chars() {
        match ch {
            '\\' => run += 1,
            '"' | '\'' => {
                text.extend(std::iter::repeat_n('\\', run * 2 + usize::from(ch == '"')));
                text.push(ch);
                run = 0;
            }
            _ => {
                text.extend(std::iter::repeat_n('\\', run));
                text.push(ch);
                run = 0;
            }
        }
    }
    text.extend(std::iter::repeat_n('\\', run * 2));
    text.push('"');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths;
    use crate::release_manifest::{ManifestAutoFrameRate, ManifestFrameRate, ManifestGameArgument};
    use std::fs;
    use tempfile::tempdir;

    fn manifest_launch_options() -> ManifestLaunchOptions {
        ManifestLaunchOptions {
            frame_rate: Some(ManifestFrameRate {
                flag: "--fps".to_string(),
                auto: ManifestAutoFrameRate {
                    fallback: 120,
                    step: 24,
                    maximum: 240,
                },
                custom_min: 1,
                custom_max: 10_000,
            }),
            frame_rate_in_game: false,
            game_arguments: vec![
                ManifestGameArgument {
                    name: "want-zoom".to_string(),
                    flag: "--want-zoom".to_string(),
                    default: false,
                    recommended: Some(true),
                    config_key: None,
                    in_game: false,
                },
                ManifestGameArgument {
                    name: "quality-control-button".to_string(),
                    flag: "--quality-control-button".to_string(),
                    default: true,
                    recommended: None,
                    config_key: None,
                    in_game: false,
                },
            ],
        }
    }

    #[test]
    fn saved_message_lists_effective_launch_option_changes() {
        let previous = LauncherConfig::default();
        let current = LauncherConfig {
            pre_launch_command: "gamemoderun".to_string(),
            launch_arguments_mode: LaunchArgumentsMode::Custom,
            frame_rate: FrameRatePreference {
                mode: FrameRateMode::Preset,
                value: Some(144),
            },
            game_args: vec![
                "--quality-control-button".to_string(),
                "false".to_string(),
                "--debug".to_string(),
                "Player One".to_string(),
            ],
            ..LauncherConfig::default()
        };

        assert_eq!(
            launch_options_saved_message(&previous, &current, Some(&manifest_launch_options())),
            "Launch options saved: frame rate: Auto -> Preset (144 FPS); pre-launch command: <none> -> \"gamemoderun\"; argument mode: DRHL recommended -> Custom; --want-zoom: enabled -> disabled; --quality-control-button: enabled -> disabled; extra arguments: <none> -> \"--debug \\\"Player One\\\"\"."
        );
    }

    #[test]
    fn saved_message_reports_when_nothing_changed() {
        let config = LauncherConfig::default();

        assert_eq!(
            launch_options_saved_message(&config, &config, Some(&manifest_launch_options())),
            "Launch options saved: no changes."
        );
    }

    #[test]
    fn empty_launch_options_text_points_to_home_before_install() {
        let temp = tempdir().unwrap();
        let config = LauncherConfig {
            install_dir: Some(temp.path().join("missing-install")),
            ..LauncherConfig::default()
        };

        assert_eq!(
            empty_launch_options_text(&config, None),
            NO_INSTALLED_LAUNCH_OPTIONS_TEXT
        );
        assert!(!frame_rate_view_state(&config, None).controls_visible);
    }

    #[test]
    fn empty_launch_options_text_mentions_manifest_when_installed_without_options() {
        let temp = tempdir().unwrap();
        let install_dir = temp.path();
        let game_dir = paths::game_dir(install_dir);
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, b"game").unwrap();
        }
        let config = LauncherConfig {
            install_dir: Some(install_dir.to_path_buf()),
            ..LauncherConfig::default()
        };

        assert_eq!(
            empty_launch_options_text(&config, None),
            NO_KNOWN_LAUNCH_OPTIONS_TEXT
        );
        let options = ManifestLaunchOptions {
            frame_rate: None,
            frame_rate_in_game: false,
            game_arguments: Vec::new(),
        };
        assert!(!has_known_launch_arguments(Some(&options)));
    }

    #[test]
    fn removed_preset_is_presented_as_a_preserved_custom_value() {
        let temp = tempdir().unwrap();
        let install_dir = temp.path();
        let game_dir = paths::game_dir(install_dir);
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, b"game").unwrap();
        }
        let config = LauncherConfig {
            install_dir: Some(install_dir.to_path_buf()),
            frame_rate: FrameRatePreference {
                mode: FrameRateMode::Preset,
                value: Some(60),
            },
            ..LauncherConfig::default()
        };
        let options = ManifestLaunchOptions {
            frame_rate: Some(ManifestFrameRate {
                flag: "--fps".to_string(),
                auto: ManifestAutoFrameRate {
                    fallback: 120,
                    step: 24,
                    maximum: 144,
                },
                custom_min: 1,
                custom_max: 10_000,
            }),
            frame_rate_in_game: false,
            game_arguments: Vec::new(),
        };

        let state = frame_rate_view_state(&config, Some(&options));

        assert_eq!(state.mode, FrameRateMode::Custom);
        assert_eq!(state.value, 60);
    }

    #[test]
    fn old_manifest_uses_disabled_builtin_display_without_changing_config() {
        let temp = tempdir().unwrap();
        let install_dir = temp.path();
        let game_dir = paths::game_dir(install_dir);
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, b"game").unwrap();
        }
        let config = LauncherConfig {
            install_dir: Some(install_dir.to_path_buf()),
            frame_rate: FrameRatePreference {
                mode: FrameRateMode::Custom,
                value: Some(300),
            },
            ..LauncherConfig::default()
        };

        let state = frame_rate_view_state(&config, None);

        assert!(state.controls_visible);
        assert!(!state.supported);
        assert_eq!(state.value, 0);
        assert_eq!(config.frame_rate.value, Some(300));
    }
    #[test]
    fn in_game_frame_rate_hides_the_controls_and_keeps_the_saved_preference() {
        let temp = tempdir().unwrap();
        let install_dir = temp.path();
        let game_dir = paths::game_dir(install_dir);
        fs::create_dir_all(&game_dir).unwrap();
        let executable = game_dir.join(game_install::game_executable_names()[0]);
        if cfg!(target_os = "macos") {
            fs::create_dir_all(&executable).unwrap();
        } else {
            fs::write(&executable, b"game").unwrap();
        }
        let config = LauncherConfig {
            install_dir: Some(install_dir.to_path_buf()),
            frame_rate: FrameRatePreference {
                mode: FrameRateMode::Custom,
                value: Some(300),
            },
            ..LauncherConfig::default()
        };
        let options = ManifestLaunchOptions {
            frame_rate: None,
            frame_rate_in_game: true,
            game_arguments: Vec::new(),
        };

        let state = frame_rate_view_state(&config, Some(&options));

        // still visible: the arguments block shares this visibility
        assert!(state.controls_visible);
        assert!(state.in_game);
        assert!(!state.supported);
        assert_eq!(state.notice, FRAME_RATE_IN_GAME_TEXT);
        assert_eq!(config.frame_rate.value, Some(300));
    }

    #[test]
    fn launch_option_view_marks_in_game_arguments() {
        let options = ManifestLaunchOptions {
            frame_rate: None,
            frame_rate_in_game: true,
            game_arguments: vec![
                ManifestGameArgument {
                    name: "want-zoom".to_string(),
                    flag: "--want-zoom".to_string(),
                    default: true,
                    recommended: None,
                    config_key: None,
                    in_game: true,
                },
                ManifestGameArgument {
                    name: "want-mana-bars".to_string(),
                    flag: "--want-mana-bars".to_string(),
                    default: false,
                    recommended: None,
                    config_key: None,
                    in_game: false,
                },
            ],
        };

        let (views, _) = launch_options_view_state(&LauncherConfig::default(), Some(&options));

        assert!(views[0].in_game);
        assert!(!views[1].in_game);
    }

    #[test]
    fn extra_arguments_read_back_as_they_were_written() {
        let args = [
            "plain",
            "",
            r"C:\Program Files\DRH\mods",
            r"C:\DRH\mods\",
            r"\\server\share",
            r"--mods-dir=C:\mods",
            "it's",
            r#"say "hi""#,
            r#"a\"b\\'c"#,
        ]
        .map(String::from);

        for windows in [true, false] {
            let line = args
                .iter()
                .map(|arg| quote_arg_for_display_for(arg, windows))
                .collect::<Vec<_>>()
                .join(" ");
            let read = game_launch::parse_command_line_for(&line, windows).unwrap();

            let expected = args
                .iter()
                .filter(|arg| !arg.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(
                read.iter().collect::<Vec<_>>(),
                expected,
                "windows: {windows}, line: {line}"
            );
        }
    }

    #[test]
    fn windows_paths_show_with_single_backslashes() {
        assert_eq!(
            quote_arg_for_display_for(r"C:\DRH\mods", true),
            r"C:\DRH\mods"
        );
        assert_eq!(
            quote_arg_for_display_for(r"C:\Program Files\DRH\", true),
            r#""C:\Program Files\DRH\\""#
        );
    }
}
