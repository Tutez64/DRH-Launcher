<p align="center">
  <img src="assets/icons/app-icon-128.png" width="96" alt="DRH Launcher" />
</p>
<h1 align="center">DRH Launcher</h1>

<p align="center">
Official launcher for <a href="https://github.com/Tutez64/Dungeon-Rampage-Haxe" target="_blank">Dungeon Rampage Haxe</a>.
Install, update, and play DRH easily, with mods and options to customize your game.</p>

## Installation

Download it for Windows, Linux, or macOS from [drhlauncher.com](https://drhlauncher.com),
or from the [latest release](https://github.com/Tutez64/DRH-Launcher/releases/latest).

### Windows

Run the `.exe` installer.

If a **SmartScreen** window appears: choose **More info**, then **Run anyway**.

### Linux

Open the `.AppImage`. If needed, make it executable first:

```bash
chmod +x DRH-Launcher_*.AppImage
```

On first launch, choose **Install** when prompted.

### macOS

Open the `.dmg`, drag **DRH Launcher.app** to **Applications**.

**Gatekeeper** may block the `.dmg` or the app the first time. If that happens,
right-click the blocked item, choose **Open**, then confirm.\
On newer macOS versions, you may also need to allow it from
**System Settings > Privacy & Security**.

## Install and play DRH

1. Open **DRH Launcher**.
2. Click **Install DRH**.
3. Click **Play**.
4. Optionally, adjust the game in **Options** and add mods in **Mods**.

## Features

- Install, update, and launch Dungeon Rampage Haxe, and optionally try its previews before their release.
- Browse, install, update, enable, and order mods from the reviewed
  [mod index](https://github.com/Tutez64/DRH-Mods-Index), with what they need;
  or install one from a zip or a GitHub repository.
- Use recommended launch options by default or adjust them as you wish.
- Optionally, use a pre-launch command, environment variables and custom extra game arguments.
- Show the live Dungeon Rampage player count (includes DRH).
- Start Steam from Home or when the launcher opens, and warn if Steam is missing or not running, or if this DRH version is based on an outdated Dungeon Rampage release.
- Show launcher and game session logs.
- Browse DRH and DRH Launcher release history, read changelogs, and install older DRH versions.
- Update itself when a new release is available.
- Make, test, and publish a mod from the command line: see
  [Making a mod](https://github.com/Tutez64/Dungeon-Rampage-Haxe/blob/master/docs/making-a-mod.md).
- For DRH before V16, which takes its frame rate from the launcher, match it to the primary display refresh rate automatically or choose a preset or custom value.
- ...more to come!

## Community

Join the [Discord server](https://discord.gg/VvWbNspZrQ) to discuss DRH and DRH Launcher,
get update notifications, and see occasional previews.

## Development

```bash
cargo run
cargo test
```

Debug builds use [fixture releases](https://github.com/Tutez64/DRHL-Release-Fixtures)
with the same archive layout as production DRH releases. Release builds use the
real DRH repository by default.

```bash
DRHL_RELEASE_SOURCE=drh cargo run
DRHL_RELEASE_SOURCE=fixtures cargo run
```

On Linux, `python3 scripts/mods-demo.py` starts the launcher on a made-up
install and mod index that show every case of the Mods page, in
`target/mods-demo/`; `--keep` reopens the last one as it was left.

- Packaging and release workflows: [docs/packaging.md](docs/packaging.md)
- Architecture: [docs/architecture.md](docs/architecture.md)
