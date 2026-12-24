# DRH Launcher Architecture

This document captures the current intended architecture for DRH Launcher.

It is a planning document, not a promise that every feature already exists. Most sections are expected to evolve as implementation, packaging and release constraints become clearer.

## Goals

DRH Launcher is the recommended entry point for Dungeon Rampage Haxe.

It should:

- install DRH from GitHub releases
- check for updates automatically
- launch DRH with user-configurable options
- provide a simple place for settings, changelogs, diagnostics and links
- manage mods, and eventually Steam shortcuts

DRH itself should remain launchable directly for debugging, recovery and advanced users, but direct launch is not the default user flow.

## Technology

- Language: Rust
- GUI: Slint
- License: GPL-3.0-or-later

The launcher is deliberately separate from the Haxe/OpenFL game runtime. This keeps update and recovery logic available even if the game installation is broken.

## Supported Platforms

The intended platform identifiers are:

```text
linux-x64
windows-x64
macos-universal
```

These identifiers should be used consistently in manifests, logs, update decisions and user-facing diagnostics. Archive names may keep their public release naming convention, but internal code should use stable platform identifiers.

## Public Names

- Cargo package: `drh_launcher`
- Executable: `DRH-Launcher`
- Window title: `DRH Launcher`
- User-facing launcher name: `DRH Launcher`
- Linux desktop app ID: `io.github.Tutez64.DRHLauncher`
- Linux desktop icon name: `DRH-Launcher`
- Steam entry for playing: `Dungeon Rampage Haxe`

Steam should point to the launcher, not directly to the game executable.

## Application and Managed Data Layout

DRH Launcher itself is installed as a platform application:

- Linux: an AppImage installed for the current user by DRHL itself
- Windows: a current-user NSIS installation
- macOS: `DRH Launcher.app`, normally copied from a DMG

On Linux, the downloaded AppImage is both the bootstrap and portable package.
When it is launched outside DRHL's managed location, the launcher offers to:

```text
copy itself atomically to ~/Applications/DRH-Launcher.AppImage
install its icon under $XDG_DATA_HOME/icons/
install its desktop entry under $XDG_DATA_HOME/applications/
remove the downloaded AppImage when possible
restart from the managed AppImage
```

This installation is per-user and does not require administrator privileges.
Choosing `Not now` keeps the current AppImage portable. Native distribution
packages may be added later, but are not a first-release requirement.

The configured `install_dir` is not the launcher executable location. It is the
launcher-managed content root containing DRH, downloads, logs and install
metadata. Keeping application files and managed content separate lets the
launcher update itself without touching the game rollback directories and lets
the game update without replacing the launcher. DRH Launcher uses a fixed
default install directory for the current platform and persists it in
`config.json` on first startup. The UI shows this path for diagnostics, but the
user does not choose a different install root in the first release.

The intended managed content layout is:

```text
<install-dir>/
  data/
    installed.json
    logs/
      launcher.log
      game/
        <active-session-timestamp>.log
        <completed-session-timestamp>.log.zst
    downloads/
    staging/
    mods.json         # how each mod in mods/ got there: index, zip or repository, and whether as a dependency; every mod's place in the order
    mod-staging/      # mod versions downloaded before they replace the installed ones
    mod-index.json    # the last mod index fetched, for the Mods page offline
    mod-index.json.etag    # the ETag it came with, to ask only whether the index changed
    mod-catalog-seen.json  # the catalog's mods already listed, to mark the new ones
    mods-noticed.json # what the sidebar's Mods badge had to show when the page was last open
    mod-cache/        # --run-mod: indexed mod versions, one folder each
    run-mod/          # --run-mod: the mods folder it composes, rebuilt each run but its data/
    run-mod-zip/      # --run-mod on a zip: the zip extracted
  Dungeon Rampage Haxe/
    current/
      Dungeon Rampage Haxe
      Resources/
      DbConfiguration/
    previous/
      Dungeon Rampage Haxe
      Resources/
      DbConfiguration/
  mods/
    enabled.json
    last-run.json
    data/
      some_mod/
    some_mod/
      mod.json
      src/
      Resources/
```

`some_mod/` is an example installed mod; folder name = `id`. `last-run.json` is written by the game when launched with `--mods-dir`, and `data/<id>/` by the mod itself (`data` is not a valid id): the launcher leaves it, through updates and uninstall. See Mods.

The exact executable names and native libraries vary by platform.

`config.json` is launcher configuration and currently lives in the platform application config directory. It should not be confused with install-owned metadata under `<install-dir>/data/`.

`data/installed.json` is owned by DRH Launcher and records what DRHL believes is installed in `Dungeon Rampage Haxe/current/` and, when present, `Dungeon Rampage Haxe/previous/`. It should be written after a successful install, update or rollback. Installed release metadata can include the release `launch_options`; the Options page should use that local metadata so it matches the installed game even when a newer release exists.

`Dungeon Rampage Haxe/previous/` is reserved for a simple rollback path. It contains the previous `current/` directory after an update replaces it.

Beside them, an install, a repair or a restore keeps the version it replaces in a hidden folder until it is done. The next of these operations clears one left behind: it goes back to `current/` when that is missing and the folder holds the current version, and is deleted otherwise.

## Install State

The launcher should model installation state explicitly instead of relying on scattered booleans.

Expected UI states:

```text
NotInstalled
Installed
UpdateAvailable
Updating
Playing
BrokenInstall
LaunchableButMaybeOutdated
```

Disk inspection only reports `NotInstalled`, `Installed`, or `BrokenInstall`. `UpdateAvailable`, `Updating`, `Playing`, and `LaunchableButMaybeOutdated` are Home overlays derived from that inspect result plus latest-release metadata, process state, and the current Home message.

`UpdateAvailable` means a newer compatible version exists and the launcher can offer or start an update. After a successful GitHub check, that latest release is cached so Restore, Stop, and a local Home refresh can still show `Update` or "up to date" without contacting GitHub again.

`Playing` means DRH was launched by DRH Launcher and the launcher still sees the child process, or remaining members of its launch tree, running. While in this state, the primary action should become `Stop` instead of launching another instance. This state is process-based UI state, not installed metadata written to disk.

`LaunchableButMaybeOutdated` means the installed game appears runnable, but the launcher cannot confirm that it is up to date or cannot update it automatically right now. Examples include offline mode, GitHub check failure, failed download, missing manifest data, or an older version that is still accepted. The primary action can remain `Play`, with a warning or secondary update action. The UI should expose the concrete reason when available, such as "Could not check GitHub releases" or "Download failed".

A later GitHub check that fails must not keep showing `Installed` or `UpdateAvailable` from a previous success. If the game is installed, Home should switch to `LaunchableButMaybeOutdated` and show the GitHub error. Restore and Stop still reuse the cached latest release when no new check has run.

`BrokenInstall` means the configured install directory exists but required files are missing or inconsistent.
When active install metadata and a matching cached archive are available, `Repair` should first reinstall the active version from the verified cached archive. If local repair is not possible, the launcher may fall back to the latest compatible release flow.

## Main UI

The default visual direction is a dark theme with orange and red accents, matching the broad color mood of Dungeon Rampage Haxe.

`slint-project.json` names the UI's main file and its Slint edition, the release whose language behavior the UI is written for. The build and the editor tooling both read it. Raise the edition only after reviewing the behavior changes that a new Slint release lists for it.

What goes wrong is told where the player started it. Home's own actions (playing, installing, updating, repairing, restoring) report on Home's support line. On another page, an action that fails shows an `ErrorBanner` at the top of that page, under its tabs: the message cut to one line, Open logs, and a close button. The Mods page keeps its own error in its state (`mods-error`); every other page shares one, `page-error`, set by `show_page_error(ui, page, message, retry)` with the page's number and cleared by `clear_page_error` once what failed goes through. With `retry`, the banner offers to try again: Versions does, for a release history that did not load. An install started from Versions that fails shows there and on Home, which follows the game's state. A link that fails reports on the page it was clicked on. A value refused in a form says so under its field only.

A status's color says what it means, from its `StatusKind`, set where the status is made and never read back from its text, and drawn by `StatusColor.of(...)`: `owned`, in `Theme.accent-gold`, the gold of the game's icon frame, for what the player has (the versions installed or kept to restore and the running launcher in Versions, the Catalog's mods they have with nothing to do, Home's "You are up to date"); `attention`, in orange, for something to do or under way (a version newer than theirs, an update, an install running, a notice); `problem`, in `Theme.text-problem`, for what went wrong; `neutral`, in the muted text color, for the rest. Home's support text takes the kind of what it says (`home-support-kind`): a release check, its message, or the passing message that replaced it. Every error text of the UI is in `Theme.text-problem`, which stays apart from the orange for color-blind eyes too (CIELAB distance 31 under simulated deuteranopia, against 11 for the orange-red errors had before). Orange is otherwise the launcher's accent, on titles, selections and links, which are not statuses, and the beige `Theme.text-secondary` the color of secondary labels, Home's version line among them.

The launcher is dark whatever the system's theme: `AppWindow` sets `Palette.color-scheme` to dark at startup, or the style's own widgets (`LineEdit`, `ComboBox`, scroll bars) would follow a light system, and on Linux turn light too when the desktop does not say its theme through the XDG desktop portal.

Slint UI colors should be defined in `ui/theme.slint` through the exported `Theme` global, then referenced by semantic names from `ui/app.slint`. New Slint components should not introduce raw color literals unless they are deliberately adding a new palette entry.

Text uses `Theme.text-font`, Outfit, set as the window's `default-font-family` and bundled as `assets/fonts/Outfit-Variable.ttf` under the SIL Open Font License (`assets/fonts/LICENSE-Outfit.txt`): one variable file holds every weight the UI asks for. Its lowercase is 14% smaller than the system fonts it replaced (Noto Sans, Segoe UI) at one size, its capitals 5%, so a text in it gives its size through `Theme.text-size(...)`, which scales it by `Theme.text-scale` (1.08) to a whole pixel: half the difference, which widens a text by as much and keeps the layouts. The launch-option toggles stay a step smaller, for the longest option names to fit three to a row in a window of the default width; text in Hack keeps its size. A character it lacks, such as one from a non-Latin script in a mod's description, is drawn in a system font. The log viewer keeps Hack. The game's interface is set in Futura Bold, which belongs to URW++ and is not shipped: Outfit was chosen among the Bold of the 777 Latin families of Google Fonts by the share of the launcher's own text it would draw differently from Futura. Each letter and digit is compared with Futura's at the same height of capitals, one that overlaps it under 72% counts as different, and each one weighs as often as it appears in the texts the launcher shows. Outfit draws 1.5% of that text differently (its `M`, `N`, `w`, `j`, `3` and `7`), and stays first with digits weighing up to a fifth of the text, which the counts and versions the launcher shows at run time come nowhere near.

Titles use `Theme.title-font`, Wendy One, bundled as `assets/fonts/WendyOne-Regular.ttf` under the SIL Open Font License (`assets/fonts/LICENSE-WendyOne.txt`): the launcher's name, Home's status and its main button, the titles of cards and of dialogs. Home's status and main button are set in capitals (`to-uppercase()`), as the game sets its titles; the longer titles elsewhere stay as written. The game's title lettering, Fat Rhino PB, belongs to Pink Broccoli Types and is not shipped; Wendy One was chosen for being closest to its spirit, heavy, round and a little irregular. It has one weight, so a title sets no `font-weight`.

A menu on a right click is the launcher's own `ContextMenu`, in the look of its lists (`AppSelect`), for the mods as for the log viewer: Slint's `ContextMenuArea` shows it in the system's look and font. It takes the arrows, Enter and Escape, and stays inside the window.

The launcher's own symbols are drawn, not written: `ui/icons/warning.svg` for ⚠ (a problem label, the Mods badge, an error banner), `close.svg` for ✕, `triangle-up.svg` and `triangle-down.svg` for the load order's ▲ and ▼, recolored by `colorize` like the sidebar's icons. Outfit has none of these, and a character the font of its text lacks has Slint ask fontconfig for a font that has it, even one the launcher bundles (Hack has ▲ and ▼, and they cost the same): the first such search of a session took about 50 ms, measured on Linux with the real caches, which the first opening of Mods paid (76 ms in place of 28). Drawn, they also look the same on every system, where the fallback font varied, and could be a color emoji. A new symbol in a label or button should be an icon too; text from mods, such as an emoji in a description, still goes through the system's fallback, which nothing avoids.

Motion is short and ends: `Theme.motion-fast` is how long a color takes to follow the pointer, `Theme.motion-medium` how long what moves or appears takes to settle (the sidebar's marker, and the `Appear` component that pages, menus and dialogs shown by an `if` fade in with). Nothing is animated while the launcher is idle, since a running animation redraws the window at each frame, which the software renderer of old machines pays for: the only one that loops is the bar of an operation whose length is not known, for as long as that operation runs.

The Versions page shows the same message and bar by its buttons while `home-busy` is set, wherever the operation was started: its buttons wait for it. Home's bar is shown while `home-busy` is set, which is the `Updating` activity, and fills with `home-progress`, the download's share from 0 to 1. Below 0, outside a download, a segment runs along it.

Home's backdrop is the game's own: `home_art` reads the two halves of the scene the game frames its window with (`Resources/Art2D/background/left.jpg` and `right.jpg`) from the installed game, on another thread, each time Home goes back to idle and those files are not the ones it shows. It scales them to 1350 pixels high, joins them with the right half fading in over the left one's inner edge, since the two were drawn to stand apart, keeps the two thirds of the scene that put its fighters under Home's panel and at its sides, and hands Home one picture of about 3.4 MiB, drawn under a scrim. Decoding the two files takes buffers several times that size for a moment: on Linux the launcher sets glibc's `M_MMAP_THRESHOLD`, without which glibc keeps such buffers once freed, 10 MiB here. The launcher's repository and its binary hold none of the game's art: without an installed game, with a release that moved the files, or with files it cannot read, which the log then says, Home keeps its plain background and its glows. The other pages show the same picture behind them, without reading it again, under `Theme.page-art-scrim`, darker at the top where text sits on the page itself; the cards, lists and fields (`Theme.panel-background`, `Theme.surface`) are 85% opaque for a little of it to show through, while dialogs and buttons keep opaque grounds.

Future versions may add more custom visual elements inspired by the game, but this is not a priority for the first implementation. The UI should stay clear, readable and practical before becoming more decorative.

An optional light theme can be added later if Slint makes it straightforward to maintain both themes without duplicating too much UI code.

The home screen should show:

- a prominent `Install DRH` button when the game is missing
- a prominent `Play` button after installation
- a prominent `Update` button when a newer compatible release is known
- a prominent `Stop` button while a DRH process launched by DRH Launcher is still running
- compact installed version / latest-version / update-progress support text near the primary action
- under the title, what `Play` launches, as a line of links: the installed version, the mods it passes (`2 mods`), and the options set away from their default (a chosen frame rate, `the game's default arguments`, `custom arguments` or `extra arguments`, the pre-launch command's program), such as `V20 · 2 mods · prime-run`. The version opens Versions on it, the mods Mods, the options Options.
- manual `Check for updates` action, and `Help` for what acts on the installed game

DRH Launcher checks for updates automatically at startup. Manual checks are still available. An update check downloads the manifest each DRH release also carries under the fixed name `manifest.json`, from `https://github.com/<owner>/<repo>/releases/latest/download/manifest.json`, where GitHub redirects to the latest release's copy and, as its API does, leaves out pre-releases and drafts. That is a download from github.com, not a request to GitHub's API: without an account, the API allows 60 requests an hour for each internet address, shared by everyone behind it, and players on a mobile connection, a VPN or a school network found them used up before the launcher started. The manifest holds all an install needs, so the update that follows asks GitHub nothing more before its download. A release made before that file is read through the API, as before: the check reads its metadata only, and the install its manifest as well.

The main navigation is:

- `Home`
- `Options`
- `Versions`
- `Mods`
- `Settings`

The home screen should stay focused on the primary install/play/update/stop flow. It should not permanently show long logs, install paths or diagnostic details. When extra context is useful, such as download progress, verification, update availability, repair, reinstall, version install, or stop in progress, it should appear as compact support text near the primary action.

Home is driven by a small view model rather than scattered widget updates. `HomeMessage` is the durable or transient text: ready, running, progress, installed, stopped, exited, config warning, notice, error, or a failed GitHub check. `HomeActivity` is the current flow: `Idle`, `CheckingUpdates`, `Updating`, or `Playing` with a stopping flag. Disk inspect, cached latest release, activity, and message are combined into the Home title, primary action, and support text.

The latest-release overlay (up to date, update available, latest version) applies only while Home is idle or checking for updates, and only for messages that are meant to show release status: ready, running, installed, stopped, and exited. Progress, notices, errors, and a failed GitHub check must not be overwritten by that overlay.

During install, repair, reinstall, or version install operations, the Home title should switch to `Updating...` while the support text shows the current step. Home error feedback should stay compact: show a short excerpt of the failure and point users to `Settings > Logs` for the full message.

The header's line stands in for its `Version: V20` and for an `Options` button by `Play`, which only repeated the sidebar: it reaches the three other pages, and says what they set. It counts the mods Play passes as `--mods-dir` does: the enabled ones, as Mods counts them in its `3 mods, 3 enabled` (the official `api` among them), but none when the arguments name a folder of their own. The frame rate shows when one is chosen rather than `Auto`, the arguments when their mode is not the recommended one or extra arguments are added. It describes the installed game, so it stays whatever the main button reads, `Update` or `Stop` included; while the installed version is unknown, the header reads `Version: unknown` as before. Its words are worked out with Home's state, and again when Home comes back into view, since mods and options change on their pages. Versions may not have its list yet when the version is followed: `wanted-drh-version` holds it until the list has it, and `reveal-drh-version` has the list bring it into view once, with ListView's `ensure-row-visible`, which also reaches rows it has not built. Only once: a list that kept its selection in view would pull the player back to it as they scroll away.

Website, Discord and GitHub links can live in `Settings > About` or another secondary location. They should be easy to find without taking space away from the primary install/play flow.

Useful secondary actions:

- check for updates
- go to options
- open a compact Help menu for recovery actions such as restore, reinstall and logs

### Version History UI

The `Versions` page shows DRH and DRH Launcher release history with changelogs
from GitHub releases. DRH entries can install a selected historical release when
a compatible package or manifest is available. Replacing an already installed
DRH version requires an explicit confirmation because older game releases may
not be playable anymore.

An entry's status (`Installed`, `Latest`, `Preview`, `Older`, `Unavailable`)
reads what is installed when the list is built. Every install, update, repair,
reinstall or restore, wherever it was started, builds the list again from the
releases already loaded (`refresh-version-statuses`), with no request: only
`Refresh` asks GitHub again. Before the list was loaded once, there is nothing
to build.

Changelog rendering is intentionally best-effort for now. Slint 1.17 provides
the public runtime `StyledText::from_markdown` API for inline styling and links,
but it does not cover the full GitHub Markdown surface needed by release notes,
such as headings, images, block quotes and fenced code blocks as a single runtime
Markdown document. DRH Launcher therefore keeps a small block-level adapter
around `pulldown-cmark`: block structure is handled locally, while inline spans
are rendered through Slint `StyledText`.

Revisit this if Slint later grows a fuller Markdown renderer; at that point the
local block adapter should be removed or reduced substantially.

## Launch Modes

The launcher should support at least two modes:

```text
DRH-Launcher
DRH-Launcher --play
```

`DRH-Launcher` opens the full UI.

Modders also get `--new-mod`, `--check-mod`, `--run-mod`, `--pack-mod` and `--submit-mod`, which run without the UI, print to the console, and exit with 0 on success, 1 on failure and 2 on wrong arguments. What each does is in the game document ([Mod repository](https://github.com/Tutez64/Dungeon-Rampage-Haxe/blob/master/docs/modding.md#mod-repository)); the checks are the ones the launcher applies at install, implemented once. The mod index's CI runs two more: `--check-entry`, on each entry a pull request adds, and `--build-index`, which writes the `index.json` it deploys. It adds to each version when GitHub says its release was published (`published`) and how many times its zip was downloaded (`downloads`), read from the releases of the entry's `source`, with `GITHUB_TOKEN` or `GH_TOKEN` when set; an entry file has neither field. What GitHub does not answer is a `note:` line and leaves those fields out: the index is still written. The counts are as of that run, so the index is rebuilt on a schedule as well as on a push.

On Windows the release build is a GUI program: a shell neither waits for it nor shows its output. The installer also puts `bin\DRH-Launcher.cmd` in the launcher's folder (`packaging/windows/DRH-Launcher.cmd`), a script that runs the `.exe` with the same arguments: from a script cmd waits for a GUI program and keeps its exit code, so `bin\DRH-Launcher --check-mod .` works from cmd as from PowerShell; the `.exe` attaches to the console it was started from for a modder command, and keeps the output or input a shell redirected to a file or a pipe, which attaching would point at the console. It is in its own folder because next to the `.exe` a shell would pick the `.exe` for the name typed without extension. It is a script and not a program: the small console program 0.4.0 to 0.4.2 and 0.5.0-alpha.1 installed as `DRH-Launcher.com`, which only started the `.exe`, was reported as a trojan by antivirus products, and the installer removes it. After Ctrl+C, cmd asks whether to end the script. Shortcuts and Steam still start the `.exe`, without a console. The launcher is not added to `PATH`: the modders' guide gives the full path.

`DRH-Launcher --play` is intended for Steam and shortcuts. It should quickly check required state, apply or prompt for important updates when needed, then launch DRH without forcing the full UI when everything is ready.

For the first release, when an update is available, `--play` opens the full UI with an explanatory message instead of updating silently. The same gate applies to mods: `--play` with a non-empty `mods/enabled.json` and a first-run mods disclosure that has not been confirmed yet opens the full UI; it does not launch DRH until the user confirms. Browsing the catalog without enabling mods does not require it. Steam shortcut integration itself is deferred until a later phase.

When DRH is launched from the launcher UI, DRH Launcher keeps the child process handle and uses it to prevent multiple launches from the same launcher instance. On Unix, the game is started in its own process group so Stop can target the whole launch tree. A 100ms timer inspects the tracked process. If it exits normally, the monitor writes the session-log result, starts compressing that log in the background, and Home returns to the idle overlay (Play, Update, or LaunchableButMaybeOutdated, depending on the cached latest release) without waiting for the archive.

`Stop` sends a graceful shutdown to the whole launch tree (`SIGTERM` on Unix, `WM_CLOSE` on Windows), then waits. Pre-launch wrappers such as `prime-run` can exit as soon as they receive `SIGTERM` while the actual game is still running, so Stop must not treat the wrapper's exit as the end of the session. After a 3-second timeout, remaining members are force-stopped (`SIGKILL` on Unix, `kill` on Windows). On the game side both signals are graceful only if DRH's main loop is pumping events: they become a window-close, and DRH runs its shutdown hooks (mod `onDispose`, Steam cleanup) from `exiting` when that is processed. A process stuck in a long synchronous step (mod compilation at boot, a hung frame) never reaches them and is force-stopped at 3 s; the launcher should not assume a Stop ran the game's cleanup. Stop requests, remaining-process waits, forced termination, and the final process result should all be written to `launcher.log` in addition to the game-session log.

Checking whether the game is still running is inspect-only: it must not take the process handle or finalize the session log. The monitor and Stop path own session finalization. When Home, close, AppImage install or uninstall, or a launcher update cannot wait for the monitor, they finalize a process that has already exited. Close, AppImage install or uninstall, and a launcher update then wait for any in-flight session-log compression so a completed session is not left uncompressed.

Closing DRH Launcher while its tracked DRH process is still running requires
confirmation. Confirming first requests a normal application shutdown, then
falls back to forced termination after a short timeout. DRHL waits for the
launch tree to exit, writes the session-log result, waits for in-flight
compression of that log, then closes. If stopping DRH or writing the session
result fails, the launcher remains open and reports the error.

This tracking only covers processes started by the current launcher instance. Detecting a DRH process launched directly by the user or by another launcher instance can be added later if it proves useful, but it should be treated carefully to avoid killing an unrelated process by mistake.

## Launch Options

Launch options are split into two categories.

Pre-executable command:

```text
mangohud
gamescope
prime-run
```

These commands are advanced user input and are executed before the game executable.

Game arguments:

```text
Dungeon Rampage Haxe <game-args>
```

DRH feature flags currently accept command-line values in this shape:

```text
--flag
--flag true
--flag false
```

Passing a flag without a value enables it. Passing `false` disables it, including flags whose game default is `true`.

Release metadata describes known game arguments. The UI currently exposes launch arguments as an explicit mode:

- `Game defaults`: launch DRH without extra launcher-provided game arguments.
- `DRHL recommended`: the launcher default, built from per-argument `recommended` values in the release manifest.
- `Custom`: use the manually entered argument string.

When the installed release has frame-rate metadata, `--fps` is always prepended from the Options control, in every mode.

The source of truth in DRH is currently the constructor of `src/brain/utils/FeatureFlags.hx`, where feature flags and their default `true` / `false` values are listed.

The preferred long-term flow is:

1. DRH extracts feature flag metadata during its own build.
2. The generated metadata is shipped with the DRH release.
3. DRH Launcher reads that metadata from the installed release or release manifest.
4. DRH Launcher presents known flags as user-facing options.

This avoids runtime source parsing in DRH Launcher and keeps each launcher version compatible with the DRH version it installs.

When launch option metadata is not available for the installed release, the UI should say so in user-facing language and still allow manual custom arguments.

From DRH V11, the release manifest also describes frame-rate policy under `launch_options.frame_rate`. The Options page then exposes Auto, Preset, and Custom. Older installed copies of V11+ that were recorded without this block can have it filled in by re-fetching that release’s manifest. V10 and earlier have no frame-rate metadata; DRHL does not probe GitHub for it.

## Updates

Game updates and launcher updates are independent release streams. DRH uses tags
such as `V10` in the DRH repository. DRH Launcher uses semantic versions such as
`v0.1.0` in the DRH Launcher repository.

### Launcher Packaging and Self-Updates

DRH Launcher releases are built by GitHub Actions with pinned `cargo-packager`
tooling:

```text
linux-x64       AppImage
windows-x64     current-user NSIS installer
macos-universal universal .app in a DMG
```

The macOS update bundle contains the same universal app for both
`macos-x86_64` and `macos-aarch64`.

Each release includes:

- the user-facing platform packages
- a cargo-packager update bundle where needed
- Minisign signatures generated from the DRHL update key
- `latest.json` for `cargo-packager-updater`
- `SHA256SUMS` for manual verification

The update private key exists only in GitHub Actions secrets. Its public key is
embedded in release builds through `DRHL_UPDATE_PUBLIC_KEY`. Release builds must
fail rather than publish packages when either key is missing.

Release builds use GitHub's `Latest` release manifest by default. Test builds
can override the launcher update manifest endpoint at compile time with
`DRHL_UPDATE_ENDPOINT`; installed builds can also be redirected for a test run
with the same runtime environment variable. Official release builds leave the
compile-time value unset.

Pushing a matching version tag builds the native packages and creates a draft
GitHub Release. The generated artifacts are tested from that draft before it is
published manually. Draft releases are not exposed through GitHub's `latest`
release endpoint, so launcher clients only discover a version after validation.

DRHL checks for its own updates independently from the DRH release check. Only
an available launcher update is shown, as a contextual notification on `Home`.
Installing it is an explicit action and is refused while a game process tracked
by DRHL is running. The downloaded package is verified with the embedded public
key before it is installed, then DRHL restarts.

On Linux, automatic updates only replace the AppImage in DRHL's managed
location. A portable AppImage first offers installation and does not silently
replace itself in an arbitrary download directory. Development binaries and
other unsupported installation formats link to the latest GitHub release
instead.

`Settings > General` exposes Linux installation and repair prominently when
needed. Once installed, AppImage management moves under advanced settings.
Linux uninstall removes the managed AppImage, icon and desktop entry, but
preserves launcher configuration, DRH installations, downloaded archives and
logs. On Windows and macOS, launcher removal is handled by the platform
installer or by deleting the installed application bundle; DRHL does not need a
separate self-uninstall action on those platforms for the first release.

Minisign update signatures do not replace platform code signing:

- unsigned Windows builds can still trigger SmartScreen
- non-notarized macOS builds can still trigger Gatekeeper
- Apple Developer ID signing/notarization and Windows Authenticode should be
  enabled when credentials are available

The packaging and updater implementation is isolated from the game installer.
`cargo-packager` and `cargo-packager-updater` are pinned because their updater is
still described upstream as preview functionality.

### Game Updates

The first game update implementation uses full archives from GitHub releases.

```text
Release name: Dungeon Rampage Haxe V1
Tag: V1

Dungeon.Rampage.Haxe.V1.Linux.tar.gz
Dungeon.Rampage.Haxe.V1.Windows.zip
Dungeon.Rampage.Haxe.V1.macOS.zip
```

Manifest support should be implemented fairly early, but existing DRH releases should not need to be republished just to add one. When a release has no manifest, DRH Launcher should fall back to the simple release and asset naming rules described above.

A release picked by its tag (installed from Versions, downloaded again when its archive left the cache, or re-read to fill in an installed copy's manifest data) is read the same way as the latest one: its `Dungeon.Rampage.Haxe.<tag>.manifest.json` is downloaded from `releases/download/<tag>/`, and its archive from beside it. Only the list on Versions, and releases without a manifest, use the API. When the API refuses a request past its limits, the error says, from the headers GitHub sends with the refusal, when to try again.

### Previews

A preview is a DRH version published to be tested before the next release, tagged `V<N>-preview.<K>`. DRH's release workflow publishes it at once as a GitHub pre-release, where a release stays a draft until published by hand. It sorts before its release: `V21-preview.1`, `V21-preview.2`, `V21`, `V22-preview.1` (`src/preview.rs`). Mods read it as tag `N`, as the game does.

The launcher offers previews only with `Offer previews of DRH` on in `Settings > General` (`drh_previews` in `config.json`, its own field: the unused `channel` is still written, because older launchers require it and fall back to the default settings without it). Off, the update check reads the latest release from `manifest.json`, which leaves pre-releases out, and never sees a preview. On, it makes one request to the API for the first 20 releases and takes the newest version among them, preview or release; GitHub's `latest` has no address for pre-releases. Only the players who turned previews on make that request. When it fails, the check fails and says why, rather than fall back to the latest release, which would tell a player on a preview that they are up to date without having looked for a newer preview. Saving the option forgets the latest version found for the other choice and checks again. It also forgets a version skipped between a preview and a release, by a restore or by an update that swapped them (`blocked_update_version`, when it or the active version is a preview): the option has just said which of the two the player wants, and Home would otherwise say it is skipped. A version skipped between two releases stays.

Going from one preview to the next keeps the version to restore where it is, when it is a release: the player can go back to the release they had before their first preview in one click, however many previews they installed since. A preview installed over a release moves the release into the restore slot as usual. Over a preview, the version kept to restore is the one Home's Update would go back to, which it then reaches by swapping the two, with nothing to download. A release older than the preview keeps the release with previews off, and the preview is removed: the player no longer wants it. With previews on, the preview moves into the restore slot, as usual: the player most likely went back to compare, and returns to it. A release newer than the preview, as the one it led to when V21 comes out, keeps the release before it whatever the option: the preview is worth nothing then. With previews turned off on a preview, Home offers the latest release as its update, saying it goes back to it. An update to the version kept to restore swaps the two folders, as `Restore` does, instead of downloading it again; that also marks the preview left behind as skipped, as a restore does.

GitHub now exposes a SHA-256 digest for uploaded release assets in the release UI and REST API. DRH Launcher can use that digest for archive verification, but it does not replace release metadata such as target platform, install layout, game feature flags or pack definitions.

The DRH GitHub repository should be represented as an internal configuration value from the beginning, even if it is not user-editable in the UI. This avoids scattering repository URLs across the codebase.

Debug builds use `Tutez64/DRHL-Release-Fixtures` by default. Release builds use the real DRH repository by default. `DRHL_RELEASE_SOURCE=fixtures` or `DRHL_RELEASE_SOURCE=drh` can override this behavior explicitly.

The fixtures repository is intended for testing manifests, missing assets and small downloadable archives without polluting real DRH releases.

Each downloadable artifact must have:

- URL
- size
- SHA-256
- target platform
- version

The update flow should be defensive:

1. Reuse a matching cached archive from `data/downloads/` when present.
2. Download to `data/downloads/` when no valid cached archive exists.
3. Verify size and SHA-256 before extraction.
4. Extract to a staging directory.
5. Validate expected files.
6. Replace the existing game directory.
7. Keep enough state for rollback or recovery.

Downloaded archives are cache entries. DRH Launcher records recently used archives in `data/downloads/cache.txt` and prunes older entries according to `config.json.download_cache_limit`, which defaults to `3`.

The launcher should not patch the running game process.

The first installation implementation installs from `data/staging/extracted/` into `Dungeon Rampage Haxe/current/`, moving the previous active version to `Dungeon Rampage Haxe/previous/` when present.

After a successful replacement, DRH Launcher should write `data/installed.json` with the active release metadata and previous release metadata when available, such as:

```json
{
  "active": {
    "version": "V14",
    "platform": "linux-x64",
    "source": "Tutez64/Dungeon-Rampage-Haxe",
    "release_url": "https://github.com/Tutez64/Dungeon-Rampage-Haxe/releases/tag/V14",
    "archive": "Dungeon.Rampage.Haxe.V14.Linux.tar.gz",
    "archive_sha256": "...",
    "installed_at": "2026-05-25T12:34:56Z",
    "launch_options": {
      "frame_rate": {
        "flag": "--fps",
        "auto": {
          "fallback": 120,
          "step": 24,
          "maximum": 240
        },
        "custom_min": 1,
        "custom_max": 10000
      },
      "game_arguments": []
    },
    "steam_buildid": 25038329
  },
  "previous": {
    "version": "V7",
    "platform": "linux-x64",
    "source": "Tutez64/Dungeon-Rampage-Haxe",
    "release_url": "https://github.com/Tutez64/Dungeon-Rampage-Haxe/releases/tag/V7",
    "archive": "Dungeon.Rampage.Haxe.V7.Linux.tar.gz",
    "archive_sha256": "...",
    "installed_at": "2026-05-20T10:00:00Z"
  }
}
```

DRH Launcher should derive installed metadata from the GitHub release and downloaded archive it used.

## Manifest Shape

When available, a release manifest should describe the release state explicitly. The exact schema may evolve, but a minimal manifest should look like this:

```json
{
  "version": "V3",
  "steam_buildid": 25038329,
  "platforms": {
    "linux-x64": {
      "archive": "Dungeon.Rampage.Haxe.V3.Linux.tar.gz",
      "sha256": "...",
      "size": 123456
    },
    "windows-x64": {
      "archive": "Dungeon.Rampage.Haxe.V3.Windows.zip",
      "sha256": "...",
      "size": 123456
    },
    "macos-universal": {
      "archive": "Dungeon.Rampage.Haxe.V3.macOS.zip",
      "sha256": "...",
      "size": 123456
    }
  },
  "launch_options": {
    "frame_rate": {
      "flag": "--fps",
      "auto": {
        "fallback": 120,
        "step": 24,
        "maximum": 240
      },
      "custom_min": 1,
      "custom_max": 10000
    },
    "game_arguments": [
      {
        "name": "want-zoom",
        "flag": "--want-zoom",
        "default": false,
        "recommended": true
      },
      {
        "name": "use-hd-assets",
        "flag": "--experimental-use-hd-assets",
        "default": false,
        "config_key": "experimental_use_hd_assets"
      }
    ]
  }
}
```

`config_key` is optional. It records the matching DRH JSON configuration key when it differs from `name`; DRH Launcher still launches with `flag`.
`recommended` is optional on each game argument. When omitted, DRH Launcher treats the recommended value as equal to `default`.

`launch_options.frame_rate` is present from V11. `flag` is the DRH CLI flag. `auto.step` and `auto.maximum` generate the preset list (`24, 48, …, 240`). `auto.fallback` is the value used when display refresh cannot be read, and must be one of those presets. `custom_min` / `custom_max` bound the Custom field. The Options page maps this to Auto (match the primary display, rounded up to a preset), Preset, and Custom.

`steam_buildid` is the official Steam public-branch BuildID this DRH release was converted from. Releases from V14 onward include it in the GitHub manifest. V10–V13 are mapped in DRH Launcher (`src/steam_buildid.rs`) instead of rewriting GitHub assets. DRHL only re-downloads an already-installed release’s manifest when that version is known to carry a missing field: `frame_rate` from V11, `steam_buildid` from V14. Older versions are not probed. The filled fields are then stored in `installed.json`.

DRH Launcher resolves `archive` against the GitHub release assets. For the first implementation, manifests should not point to arbitrary external download URLs.

Later versions of the manifest can add:

- pack definitions
- compatibility metadata
- release channels
- changelog metadata

If no manifest is present, DRH Launcher should use the GitHub release name, tag, asset naming rules and GitHub-provided asset digests as a fallback.

## Trust and Security

DRH Launcher downloads and installs executable code, so update behavior must be conservative.

Rules:

- verify SHA-256 before extracting or installing any archive
- never launch a downloaded artifact before verification
- treat GitHub releases from the configured DRH repository as the initial trusted source
- do not silently follow release metadata to arbitrary third-party download domains unless this is explicitly allowed later
- mod artifacts are that allowed exception: URLs come from the index we control, and each download is still size + SHA-256 verified against the saved bytes. Follow redirects only back to the indexed host, or to `release-assets.githubusercontent.com` when that host is `github.com`
- log enough detail to diagnose failed downloads, invalid hashes and extraction errors

Cryptographic signatures may be added later, but SHA-256 verification against GitHub release metadata is enough for the first implementation.

## Failure and Recovery

The update flow must tolerate partial failure.

Expected behavior:

- interrupted downloads stay in the cache and can be retried or discarded
- invalid hashes abort installation and keep the current game unchanged
- extraction happens in `data/staging/`, never directly over the current game
- replacement happens only after validation succeeds
- failed replacement should keep or restore the previous launchable game directory when possible
- a successful replacement should move the old `Dungeon Rampage Haxe/current/` directory to `Dungeon Rampage Haxe/previous/`
- an existing `Dungeon Rampage Haxe/previous/` can be removed before creating a new rollback copy
- updates should not proceed while the game is running
- partial or inconsistent installs should be reported as `BrokenInstall`

The launcher should prefer a clear recovery action over silent repair when data loss or unexpected deletion is possible.
Repairing or reinstalling the active install replaces only `Dungeon Rampage Haxe/current/` and preserves `Dungeon Rampage Haxe/previous/` when present, so an existing rollback target is not lost during recovery.

The initial rollback model is intentionally simple:

```text
Dungeon Rampage Haxe/current/   active version
Dungeon Rampage Haxe/previous/  previous version, if available
```

For example, if a user updates from `V7` to `V9`, `Dungeon Rampage Haxe/previous/` should contain `V7`, and `installed.json.previous` should record that it is `V7`. This allows the launcher to offer a clear rollback target even if an intermediate release such as `V8` was skipped or known bad.

The UI always shows `Restore previous version` in the Help menu. The action is enabled only when `installed.json.previous` exists and `Dungeon Rampage Haxe/previous/` exists on disk. When rollback metadata exists but the directory is missing, the button stays visible and disabled, matching the reinstall control. Restoring swaps `current/` and `previous/`, so the version being replaced remains available as the next rollback target. The replaced version is also recorded as `blocked_update_version`: if the user restores from `V10` to `V9`, `V10` should not be proposed again automatically, but a later release such as `V11` should be offered normally. Full multi-version management can be added later if there is a real need.

Help-menu recovery actions such as restore and reinstall do not require an extra confirmation dialog. Restore is reversible in one click and both actions are labeled explicitly from installed metadata.

Destructive or potentially surprising actions should require confirmation, including:

- replacing the installed game with a selected historical release from `Versions`
- uninstalling the Linux AppImage
- closing DRH Launcher while a tracked DRH process is still running
- uninstalling DRH when that action exists
- removing Steam shortcuts

## Partial Updates

GitHub does not provide practical partial downloads from release archives. To avoid downloading the full game for small updates, DRH Launcher should later support pack-based updates.

Example packs:

```text
core
resources-config
resources-ui
resources-audio
resources-art2d
resources-art3d
```

Each release manifest still describes a complete install state. The launcher downloads only packs whose hashes differ locally.

This is preferred over incremental `Vx -> Vx.y` patch chains because it keeps fresh installs, skipped versions and rollback easier to reason about.

## Version History

The launcher exposes a `Versions` screen below `Mods`. It has two sub-tabs:

- `Dungeon Rampage Haxe`
- `DRH Launcher`

Both tabs load GitHub release history and show the selected release changelog in
the launcher UI. Changelogs are parsed from GitHub release Markdown and rendered
as readable in-app blocks for headings, paragraphs, lists, quotes, code blocks
and separators.

The DRH tab lists releases from the configured DRH release source, previews
included, marked `Preview`; `Latest` marks the latest release, below any newer
preview. It marks whether
the current platform has an installable asset, and allows installing or
replacing the installed DRH version with a selected release. Before installing a
selected release, the launcher re-fetches that release by tag and uses manifest
metadata when available. Replacing an already installed version requires an
explicit confirmation action.

The DRH Launcher tab is informational for now. It shows published DRHL releases,
including changelogs and links to GitHub. Installing older launcher versions
from inside DRHL is intentionally out of scope because launcher self-updates use
the signed latest-release updater flow.

Older versions must be presented as potentially incompatible with:

- current saves
- current mods
- current servers or APIs
- current launcher assumptions

Installing an older version should be an explicit replacement action.

## Local User Data

Dungeon Rampage Haxe is currently entirely multiplayer and does not store local save data that DRH Launcher needs to preserve.

Even so, the launcher should avoid deleting unrelated files in the install directory. Reinstall and uninstall actions should operate on files and directories owned by DRH Launcher whenever possible.

## Steam Integration

The Home screen shows Steam-related status because DRH authenticates against official servers. Notices share one card above Play: never more than one visible message, with dots to cycle when several apply. Hovering the card opens a popover with the full detail. Play is never blocked.

The local library scan (`steamlocate` and related filesystem checks) runs after the first Home paint so it does not delay the window. Until that probe finishes, Home does not show Steam-missing, Steam-closed, or ownership notices, so those do not flash from an unprobed default. The official-update notice can still appear: it uses the installed release and network BuildID, not that scan.

Priority, highest first:

- whether the Steam client is installed (`steamlocate`, local filesystem including extra libraries, Flatpak, and Snap) and whether it is running (pid files and process list). `steamlocate` does not report a running client, so that check stays local. When Steam is installed but not running, the notice carries a **Start Steam** button
- compare the installed release’s `steam_buildid` (manifest, then the V10–V13 catalog) to the live public-branch BuildID from Steam product info (`api.steamcmd.net`, a public PICS cache). If they differ, warn that this DRH version may no longer connect. If a newer DRH release is already available (including after a rollback), tell the user to update or restore that latest release; if they are already on the latest DRH, tell them to wait for the next DRH release
- if official Dungeon Rampage is not found in the local library, hint that DRH needs an **owned** copy to connect. Installing the official client is not required. The game name on that notice opens the Steam client store page (`steam://store/3053950`), with the web store as fallback. Local files can only see installed apps, so owned-but-never-installed cannot be distinguished from unowned without Steamworks. Dismissing that hint hides it permanently (`hide_official_ownership_notice` in the launcher config); it can be turned back on in Settings → General

**Start Steam** (`steam_start.rs`) runs the client found by that scan with `-silent`, so that it starts in the background: `steam.exe` of the Steam folder on Windows, `steam`, `flatpak run com.valvesoftware.Steam` or `snap run steam` on Linux according to where the folder is, `open -g -a Steam` on macOS. If none of these can be run, it opens `steam://open/main` through the system handler, which cannot ask for a silent start. Steam is started in its own process group, without the launcher's AppImage and desktop-identity environment, and is reaped when it exits: a zombie would still count as a running Steam. The notice then reads `Starting Steam…`, with Steam checked every second instead of every ten, until it is seen running; after 45 seconds without it, the button comes back. A start that could not be run is logged and reported in the Home status.

With `start_steam_with_launcher` in the launcher config (off by default; Settings → General → Steam), the same start runs once as the launcher opens, after the first scan, when Steam is installed and not running.

The first click on **Start Steam** also asks, in the notice card, whether to turn that setting on: `Starting Steam… Do it each time the launcher opens?`, with **Yes** and **No**. While Steam starts, the question stands in for the Steam notice; it then stays, whatever becomes of Steam, until it is answered or the launcher closes. Either answer is kept (`start_steam_offer_answered`), as is turning the setting on in Settings, so Home asks once; an unanswered question is asked again at the next click in another run. The question is not a problem: the launcher log, which follows the notices, leaves it out.

The Home chip shows the live concurrent-player count from Valve’s `ISteamUserStats/GetNumberOfCurrentPlayers` for `appid` 3053950 (no API key; Valve caches this for about five minutes). That figure covers both the official client and DRH, which use the same servers. Hovering the Home chip opens a popover that spells that out.

Network failures hide the official-update notice and the player count. A later failed refresh keeps the last known player count.


### Steam shortcut

When implemented, it will be best-effort because Steam does not expose a simple public desktop API for non-Steam shortcuts.

Target behavior:

- add a Steam shortcut named `Dungeon Rampage Haxe`
- point it to `DRH-Launcher --play`
- optionally remove shortcuts created by DRH Launcher

The UI should make this explicit and avoid treating Steam shortcut editing as guaranteed.

## Mods

The modder commands ([Launch Modes](#launch-modes)) and the Mods page exist. The runtime design lives in the game
repository: [docs/modding.md](https://github.com/Tutez64/Dungeon-Rampage-Haxe/blob/master/docs/modding.md).
That document is the source of truth for how mods load, compile (hxScript /
cppia in the game process), how they are published, and how they talk to DRH.
This section only covers what DRH Launcher should do.

The launcher orchestrates mods. It does not compile them, does not patch
`Dungeon Rampage Haxe/current/`, and does not overlay files destructively.
Compilation happens in the game process at load time. Every mod builds
on the official `api` mod, which the launcher installs like any other
dependency. The launcher surfaces `uses` (`extends` / `replace`, empty
for a mod using only the `api` mod) as tags and warnings. Host details
stay in the game document.

Discovery uses an **index we control**, not a third-party store and not
Discord as a catalog. The index lists artifacts (`id`, version, SHA-256,
URL, plus the `mod.json` fields), not author repositories. A new mod version is
not offered until it is in the index. A later website can consume the
same index. The launcher reads it from the game document's URL;
`DRHL_MOD_INDEX_URL`, at compile time or at run time, points a test build
at another one, as `DRHL_UPDATE_ENDPOINT` does for updates.

Layout, under the managed install root, outside the replaceable game tree:

```text
<install-dir>/
  Dungeon Rampage Haxe/
    current/
    previous/
  mods/
    enabled.json
    last-run.json
    some_mod/         # folder name = id
      mod.json
      src/
      Resources/
```

A directory without `mod.json` is not a mod. `mod.json` is a shared
launcher/game contract (identity, version, the `api` version it needs,
the DRH tags it was built for when it uses `extends` / `replace`, entry
class, declared `uses`, versioned `dependencies`). `id` is snake_case, 3–64
characters, starts with a letter, no trailing underscore, and is neither
a Haxe keyword (`class`, `new`, `var`, `macro`, `switch`, …) nor a
Windows reserved device name (`con`, `nul`, `aux`, `prn`, `com1`–`com9`,
`lpt1`–`lpt9`): it is also the mod's Haxe package on the game side
(`mods.<id>`) and its folder name, so the launcher never converts it.
The full keyword list lives in the game document; launcher, index CI and
game apply the same one.

`api` and each dependency take a version (`"1.2"`: same major, not
older; with major `0`, same minor). Enabling a mod installs and enables
its missing dependencies, `api` included, from the index: for each id,
the highest version that satisfies every enabled mod naming it. Only its
own are enabled: a mod the user disabled stays so for the others. For an
`extends` / `replace` mod such as `api`, one whose `drh` contains the
installed tag comes first; when none does, install the highest
satisfying version anyway, with the `drh` warning. One version per id; when none satisfies everyone, keep
the installed one and warn. No backtracking. An `api` version listing a
new DRH tag is indexed before that release is published (see the game
document). After a DRH install, update or rollback, resolve again: the Mods page does it when it next fetches the index. The game does not check
versions, only that dependencies loaded.

A dependency cycle is not an error: the game compiles all enabled mods
in one batch, so mutual imports work; only the init order inside the
cycle is undefined. The launcher never refuses to enable for that. The
schema is in the game document.

v1 Mods page: a **minimal catalog**, not a placeholder and not a polished
store.

- fetch and cache the index. An unknown `format` is refused with a
  request to update the launcher; `yanked` versions follow the game
  document. Artifact URLs are author-hosted and come from the index;
  verify the size and SHA-256 of the saved bytes. Redirects:
  [Trust and Security](#trust-and-security)
- list available mods (name, version, author, `description`, DRH
  compat, `uses`). For each mod, the page shows, installs and offers as
  an update the version the dependency rule above would pick for it.
  Version and `drh` warnings follow the game document and never block
  Play. A mod's labels have four levels: neutral (`extends`,
  `dependency`), a yellow warning, without ⚠, for what may keep it from
  working with nothing to do about it yet (built for another DRH tag,
  `DRH 20`: such a mod often keeps working, and right after a DRH release
  most `extends` mods would carry a problem otherwise; `interpreted` or
  `mixed`, what of it the last game could not compile, which is slower and
  often broken), an orange ⚠ for
  what asks for an action (a dependency missing, `⚠ failed`), and red for
  what the player should know before trusting it (`not reviewed`). A
  mod's `⚠ failed` says in its tooltip when it was built for another DRH
  tag, which may be why. `author` is never shown alone: next to it, the
  GitHub owner of the mod's repository (the index entry's `source`, or
  the repository link it was installed from), once when they are the
  same. Search covers the name, the `id` and that owner, not `author`, which anyone can write; each tab keeps its own search, sort, open page and scroll position. Each list has a sort, the one last chosen (`mods_sort` in `config.json`). Installed: the load order (the only one that shows the arrows to change it), the name, the mods with an update first, or those with problems first: the most ⚠ labels, then the most yellow warnings, then `replace`, `extends` and the API, then the version published the longest ago, the load order breaking ties. It counts what a card shows, so a disabled mod, whose dependencies and last game are not checked, sorts by its own labels; `not reviewed` is about trust, not about working, and is not counted. Catalog: the downloads of every version together, which it starts with, those of the offered version, when the first version was published, when the offered one was, or the name. The first sort is for who opens the catalog for the first time; neither date is, so that the default order rewards no one for releasing often. Sorted by name, a search lists first the names that start with it, then those that contain it. The dates and download counts are the index's (`published` and `downloads` on each version, which `--build-index` reads from the mod's GitHub releases): a card shows its downloads as `all versions (offered version)` and the date it is sorted on, a mod's page says both; a mod the index counts nothing for shows none and sorts last. The Installed list can show only the enabled mods (**Hide disabled**, kept in `config.json`): a mod disabled from it stays listed until the list is left, for its row not to vanish under the click, and the arrows then move a mod past those not listed, which keep their places. The Catalog can list only the mods that are not installed (**Hide installed**, kept in `config.json`); the count beside the search then reads `5 of 26 mods`, as it does for a search, and a mod installed from its page keeps that page open, leaving the list once it is closed. There is no filter on the DRH a mod was built for: that label is a warning, not a verdict, and right after a DRH release it would hide most of the catalog. A mod that joined the catalog since the user last had it listed is marked: the Catalog tab counts them (`Catalog · 2 new`) until it is opened, and their cards carry a filled `NEW` mark after their name until the launcher closes, or until it is opened on newer ones, which are then the ones marked: the count is the marks to find. The launcher keeps the ids it has listed (`data/mod-catalog-seen.json`) rather than a date, since a mod joins the index days after its release was published; the first time, none is new. A mod installed from a
  local zip has no owner to show; it keeps its not-reviewed label. A
  sideloaded mod's `name`, `author` or
  `description` past its length limit (game document) is cut after its
  last whole word, with "…", not refused. A mod's page shows its `description`, then renders its long
  description like a changelog: the index entry's `longDescription`, or,
  when the mod is not in the index, the part of its `README.md` the game
  document's markers show (all of it when they are malformed; nothing
  when its shown zone is empty). The page links the mod's
  repository when it has one: the index entry's `source`, or the
  repository link it was installed from. A link in that text, as in a
  changelog, opens only a web address (`https://` or `http://`): the
  system opens whatever it is handed, a file's path or a `file:` address
  as a file or a program.
- install: download zip, verify SHA-256, extract under `mods/<id>/`
  using the same archive path rules as game releases (no `..`, no
  absolute paths, files and directories only). `id` must match
  `^[a-z][a-z0-9_]{1,62}[a-z0-9]$` and be outside the Haxe keyword and
  Windows reserved-name lists; otherwise refuse the install. No
  uncompressed size cap.
- show installed vs listed; enable or disable; load order. One list
  orders every installed mod, a disabled one keeping its place for when
  it is enabled again; `enabled.json` gets the enabled ones in it, and a
  hand edit there reorders them among their places. The written
  order is the user's: the game starts every mod after its dependencies
  (`api` included) whatever their place in the file. A dependency that
  cannot be installed or that the user disabled gets a warning, not a
  block; the game then fails the mod (`dependency <id> missing`). On the
  Mods page scan (not during `--play`), drop `enabled.json` ids whose
  folder is gone and rewrite the file. The game skips those ids, logs, and
  records `skipped` in `last-run.json`.
- remember which mods were installed as a dependency (recommended). A
  `dependency` label names the enabled mods that need a mod; once none
  does, one installed as a dependency gets a `not needed` label to
  disable or uninstall it; disabled while needed, a `⚠ needed` one. A
  mod's README never has to say it is installed with others. `api` is no
  exception: installed with the first mod that needs it, it gets none of
  these labels.
- an action that installs, updates or enables other mods (the `api`
  aside), or would add
  problems (a needed mod disabled or
  uninstalled, a dependency missing or not fitting; not the yellow
  warning of a mod built for another DRH tag), lists them and asks first;
  uninstalling always asks. Actions and their warnings go to the launcher
  log; a failed one shows in a line above the list, until dismissed or an
  action succeeds.
- offer updates when the index has a newer artifact for the same `id`;
  for a mod installed from a repository link, when that repository's
  latest release is newer (checked with the index, one GitHub API call
  per such mod). An update keeps a disabled mod disabled: its folder
  alone is replaced, and what it needs is settled when it is enabled.
  **Update all**, in Installed while a mod has an update, updates them
  one after the other in the load order; it always asks first, listing
  each mod with its installed and its new version, since the click alone
  does not say which they are, then what the updates change besides and
  the problems they would add, as any action. One that fails does not
  stop the others; the line above the list then says which were updated
  and which were not
- show by Mods in the sidebar what the page has that it did not have
  when it was last open, marked as the page marks it and without a count,
  which the page's tabs give: ⚠, outlined as a label, for the problems
  (an enabled mod's ⚠ labels, and the mods the last game failed or
  skipped; not the yellow warnings), `Update` or `Updates`, in the words
  and color of a card's status, for the updates, each by the version it
  brings, and `NEW`, filled as on a card, for the catalog's mods not
  listed yet, only for a player with mods of their own, the official
  `api` aside. The most pressing only. Opening the page, whatever its
  tab, takes the badge down: what it had then (`data/mods-noticed.json`)
  is not shown again, so a badge never stays on what the player chose to
  leave as it is; a problem that went away and came back, or a newer
  version of a mod already offered an update, shows again. A player who
  never opened the page since the badge exists gets `NEW` once DRH is
  installed, until they open it, and nothing more about new
  mods while they have none; one who had opened it before (the catalog's
  `mod-catalog-seen.json`, or mods installed) gets the badge for all the
  page has. The page's own counts and labels do not change. The launcher
  reads what is installed and the index's copy at startup, fetches the
  index then and every hour, and reads the installed DRH and the last
  game's report every minute and when a game exits. These fetches are of
  the index alone, which is on GitHub Pages, and ask only whether it
  changed (its `ETag`): the index is rebuilt about once a day. They never
  ask GitHub's API: the latest release of a mod installed from its
  repository is read with the page's own fetch, as before, and its update
  shows in the badge from then on. Neither do they resolve the
  dependencies again, which only the page does
- a right click on a mod's card or row opens a menu of its page's actions,
  from the same `actions(...)`, made when it opens. It keeps the mod it was
  opened on (`Page.menu`), not its place in the list, which may change
  meanwhile, and runs what its page's button does, with the same
  confirmations. The labels and buttons over the card or row take the
  pointer, so each passes a right click on (`menu-requested`)
- copy the link of an index mod's page on the website
  (`https://drhlauncher.com/mods/<id>/`), from its page or its menu. A mod
  installed from elsewhere has none, even under an id of the index: it may
  be another
- open the mods folder. **More mods** links to Discord to share a mod
  idea and to the website's copy of the game repository's
  `docs/making-a-mod.md`, then, set apart, installs from a local zip or from a GitHub repository link. A mod installed either
  way is not index-reviewed: labeled so, and installing it always asks
  first, saying so, and what it replaces. Its dependencies come from the
  index. A zip holds its `mod.json` at its root or in its only folder (a
  repository's source zip). A link installs from the repository's
  latest published release, never a branch: the entry the mod release
  workflow attaches next to the zip gives its size and SHA-256; a
  release without one is refused. The link is remembered for updates.
- empty states point at **More mods**
- pass **`--mods-dir`** as a quoted absolute path to `<install-dir>/mods/`
  (paths may contain spaces) when a mod is enabled, and write
  `enabled.json` there. Launch arguments that already name a
  `--mods-dir` keep it: the launcher adds none and does not touch that
  folder's files (a modder's own folder). Same shape as the game
  document (draft):

  ```json
  {
    "mods": [
      { "id": "example_hud" },
      { "id": "chat_macros" }
    ]
  }
  ```

  Array order is the user's load order; disabled mods are omitted. Do not put
  enablement in `current/` or in each `mod.json`. Without the flag the
  game loads no mods.
- after Play, read `last-run.json` from that folder (game-owned: per-mod
  `ok` / `failed` / `skipped`, `compiled` / `interpreted` / `mixed`; a mod
  whose dependency failed is `failed` too, `dependency <id> failed`; plus a header
  with `drh`, UTC `started`, and `ready`). `drh` is the tag-number
  string of the game that wrote the file (`"20"`, no `V` — same space
  as `mod.json`; compare to `installed.json` by stripping `V`). Show it
  on the Mods page: a line above the Installed list sums the last game up
  with the process state, and a mod gets `⚠ failed`, `⚠ skipped`,
  `interpreted` or `mixed`, the last two as yellow warnings (the `error`
  in its tooltip) while it is
  enabled in the version that ran. A file from another DRH tag is
  ignored; a preview writes its tag as `21-preview.1`, read as 21. Read when the page is shown, every 2 s while a game started
  with the mods folder runs, and once it exits. Delete `last-run.json` before each Play with
  `--mods-dir` (`--play` included), so a file present is this run's.
  A missing file means the game is still booting while the process is
  alive, and that it crashed before its first write once it has exited
  (or there was no Play yet). A file that does not parse (read during
  a write, or cut by a crash) is read again once shortly after, then
  treated as missing. `started` is only shown. `ready` is `false` from
  the first write (after `onInit`) until the game's `onReady` hook has run; read it with the
  tracked process state: process alive + `false` is "still loading",
  process exited + `false` is "boot stopped before the game was ready"
  (service discovery failed, cheat block), never a green `ok`. An
  account without an active avatar reaches `onReady` and reports
  `true` even though no town appears; the launcher does not try to
  detect that. Not live IPC. The game also logs one line per mod at
  load; the session log already captures that.
- show the strongest of `uses`: `replace` > `extends` > stable only
  (labelled `API`); recommend stable only. Warn that `extends` may break
  on DRH updates and that `replace` may clash with other mods (overlap of
  rewritten methods/fields/`new`). One exception: the mod whose index
  entry's `source` is `Tutez64/DRH-Mod-API`, built into the launcher, is
  shown without that label or warning, since its compatibility follows
  DRH's releases; its `uses` and `drh` still drive which version is
  installed. It is recognized by that source, never by its `id`, its
  `author` or its owner alone: a sideloaded `api` is not. No other mod
  gets a status of its own; the owner shown next to `author` says who
  made it
- once, a first-run disclosure before the user actually plays with mods
  (code in-process, official servers, updates, replace clashes,
  how to return to vanilla, one line that DRH/mods are not the official
  client). Stored in launcher config; do not show every launch. It comes
  before the first install or enable, and before Play when Play would
  pass the mods folder; Continue goes on with it. `--play` in that case
  opens the full UI with it shown, and Continue plays. Browsing the
  catalog does not require it; an About mods link by the Mods page's tabs shows it again.

Out of v1: ratings, comments, galleries, collections, a publishing UI
(the modder commands cover publishing), Thunderstore/Nexus as identity.

The launcher must not copy, patch, or verify overlay files inside
`Dungeon Rampage Haxe/current/`.

## Settings

`Settings` is the launcher-specific area. It is split into sub-sections:

- `General`
- `Logs`
- `About`

`General` shows, in this order, what players change most first: the four cards a window of the default size shows without scrolling are Steam, the notice, previews and Storage.

- an `Application` card for Linux AppImage installation or repair when needed, with the active AppImage path and an action to open its folder
- `Steam`: whether the launcher starts Steam when it opens
- `Official Dungeon Rampage notice`: whether Home shows it
- `DRH previews`: `Offer previews of DRH`, off by default, described in [Previews](#previews)
- `Storage`: the install directory, described as the folder that contains launcher data, downloads, logs and `Dungeon Rampage Haxe/`, and an action to open it
- `Download cache`: `download_cache_limit`, with clear help text explaining that it controls how many verified release archives are kept in `data/downloads/` for faster reinstalls, repairs and rollbacks
- an advanced section, collapsed by default, for diagnostics-only details such as the `config.json` location, and the installed Linux AppImage's management

`Logs` should include:

- a recent in-app launcher log view, labeled with the displayed logical line count
- a game-session log view with a session list showing started time, version and duration
- a display-settings control in the game-session viewer header, with `Hide Haxe warnings` on by default, that omits DRH's repeated Haxe iteratee FIXME lines from the session viewer only
- selection and copy of a snippet from either view
- a refresh action
- an action to open the logs directory
- an action to open a selected game-session file

`About` should include:

- DRH Launcher version
- website, Discord and GitHub project links
- license information
- technology credits

Full self-uninstall may require platform-specific packaging support.

## Logging

DRH Launcher should write logs under:

```text
data/logs/launcher.log
data/logs/game/<active-session-timestamp>.log
data/logs/game/<completed-session-timestamp>.log.zst
```

`launcher.log` contains DRH Launcher diagnostics. Each DRH process launched by the
launcher gets a separate game-session log containing launch metadata, the game's
standard output and standard error, and the final process result.

Game output is written directly to an uncompressed `.log` while the process is
running. When the session ends, the launcher appends the result footer
(Ended, Duration, Result) immediately. From the GUI, Zstandard compression at
level 10 then runs on a worker thread so Home stays usable. `--play`, and a
launch that fails before the process starts, compress on the calling thread
instead. The archive is an independent Zstandard file. It starts with a small
zstd skippable frame that stores Started, Version and Duration so the session
list does not have to decompress the game output. The original `.log` is
removed only after the `.log.zst` has been written successfully. Closing the
launcher, installing or uninstalling the AppImage, or applying a launcher
update waits for any in-flight compression so a completed session is not left
uncompressed. Legacy archives without that prefix are rewritten with one in
the background the first time Settings > Logs is opened, with a progress line
on that page. Until that rewrite, other list callers read only the start of
the decompressed stream.
An uncompressed `.log` therefore represents an active session, a session whose
archive is still being written, or a recoverable session whose finalization was
interrupted or failed. The viewer handles those states. Sessions are not deleted
based on their count. Session filenames use sortable UTC timestamps so a specific
play session can be identified and shared.

The launcher provides an in-app log viewer in `Settings > Logs` with separate
launcher and game-session views, plus actions to open a selected session or the
logs directory in the platform file manager. Game log lines use the five DRH
severity levels: `DEBUG`, `INFO`, `WARN`, `ERROR` and `FATAL`. Completed session
entries show the game version and duration. The selected session's viewer footer
shows the displayed logical line count and on-disk file size. Display options
live in the viewer header. By default the session viewer hides DRH's repeated
Haxe iteratee FIXME lines (`hide_haxe_iteratee_log_lines`, on unless turned
off). That filter is a view option only: the session file is not rewritten. The launcher log viewer shows at
most the last 24 KiB of `launcher.log` and labels that window as a recent
extract when the file is larger. Opening a compressed session externally creates
an uncompressed copy in the system temporary directory so it can be handled by a
regular text editor.

The log viewer measures its available layout width using the bundled Hack
monospace font used for display, then splits logical lines into fixed-height
visual rows. Bundling the font keeps character measurement consistent across
platforms. Those rows stay virtualized, which keeps large files quick to load
and prevents the scrollbar geometry from changing while scrolling. Resizing the
viewer recalculates the segments without changing the underlying log file or
losing content.

Display wrapping prefers whitespace, then commas, semicolons or colons near the
right edge before falling back to a hard character boundary. The launcher keeps
the launcher log scroll position and a separate scroll position for every game
session file while navigating between screens and sessions.

The viewer is a selectable log surface, not a text editor. Users can highlight a
snippet with click-and-drag, extend it with Shift-click, select a visual row
with double-click, or select everything with Ctrl+A / Cmd+A. Copy uses Ctrl+C /
Cmd+C when there is a highlight, or the context-menu Copy action. Context-menu
Copy with no highlight copies the currently shown log. Escape clears the
highlight. Dragging a highlight to drop it elsewhere is not offered. Slint 1.17
`DragArea` starts an in-process drag and sets the cursor to `NoDrop` until a
`DropArea` in the same window accepts it. That cursor appears as soon as the
drag begins, still inside DRHL, because the log viewer has no drop target. The
winit backend also does not start an OS drag, so the same gesture cannot deliver
text to another application. Copy remains Ctrl+C / Cmd+C or the context menu.

Selection must not replace the virtualized colored `ListView` with one
multi-line `TextInput`. A single input lays out the whole file, drops per-line
severity colors, and becomes too slow on large game sessions. Pointer tracking
therefore lives on a pane overlay so a drag can cross rows that have been
virtualized away. Wheel scrolling is forwarded to the `ListView` so Flickable
keeps its smooth scrolling. While a drag is held outside the pane, auto-scroll
speed increases with distance from the edge.

Copied text is reconstructed from the selected visual rows but must match the
currently shown log: wrap continuations are concatenated without inserting extra
newlines, and hidden Haxe iteratee warnings are omitted. Sharing a snippet
therefore looks like the displayed log, not like the wrapped display. The
session file on disk is unchanged; `Open selected file` exposes the raw log.

Launcher log writes should be best-effort: failure to write diagnostics must not
break install, update or launch flows. A game-session log must be created before
DRH is launched so graphical launches do not silently lose game output.

When no install directory is configured yet, launcher diagnostics should still be
written under the default install directory path so startup and first-install
activity is not lost. On first startup, DRH Launcher should persist that default
install directory in `config.json`, create the managed logs directory, and use
the same path for log viewing and `Open logs folder`.

Install and update logging should follow a simple split:

- atomic file operations and metadata writes are logged from the installer layer as they happen
- the final user-facing outcome for install, repair, reinstall, and restore is logged once from the UI orchestration layer

Hash, size, extraction, and install failures should be written at `ERROR` level at the point of failure. Successful install outcomes should not be logged twice by both the orchestration layer and its caller.

Log entries and session metadata use readable UTC timestamps.

Logs should be useful for diagnosing:

- update checks
- downloads
- hash verification
- extraction
- install replacement
- game process start, exit and stop actions
- game launch failures
- Steam shortcut actions
