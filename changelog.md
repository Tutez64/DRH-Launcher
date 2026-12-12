Working changelog for the next release. Update it as work lands.
The release workflow puts these sections, as the tag has them, in the GitHub release notes under `Changelog`; empty sections and bullets are left out. Edit a release's draft there to change them.
In each section, what matters to the most players comes first. What only people making mods will use goes under `For modders`.

### Added

- Mods: Installed can list the mods with problems first: those with the most ⚠ labels, then the most yellow warnings, then those that rewrite or build on the game's code, then the oldest versions.
- Mods, in the sidebar, shows what came since you last opened it, marked as the page marks it: ⚠ for a problem (a mod the last game failed, a dependency missing), `Update` for updates, `NEW` for mods new in the catalog once you have mods of your own. Opening Mods takes it down, and what it showed is not shown again until something changes. If you never opened Mods, `NEW` points at it, once. The launcher checks the index at startup and every hour, without GitHub's API.
- DRH previews: versions of DRH to try before their release, to find what goes wrong in them sooner. With `Offer previews of DRH` on in Settings, Home offers the latest preview when it is newer than the latest release. The release you had before your first preview stays ready to restore, from one preview to the next. Turn the option off, and Home's Update goes back to the latest release, in a moment when it is the one kept to restore. Versions marks previews as `Preview`, and `Latest` stays on the latest release.
- The pre-launch command can set environment variables for DRH, written `NAME=value` before the program as in a shell, such as `DRH_RENDER_THREADS=1 prime-run`, or alone, such as `DRH_RENDER_THREADS=1`, to start DRH directly with them. The game's log shows them at the start of its command.

### Improved

- Home's header says what Play launches: `V20 · 2 mods · 120 FPS · prime-run`, in place of `Version: V20`. Each word opens its page: the version Versions, on that version, the mods Mods, the options Options. Only the mods, and the options you set away from their default, show. Home's Options button, which repeated the sidebar, makes way for it.
- Titles, and the main button of Home, use the launcher's own font, in the spirit of the game's: they look the same on Windows, Linux and macOS. Home's status and its main button are in capitals, as the game's titles are.
- The launcher's text uses its own font, Outfit, close to the one the game's interface uses: it looks the same on Windows, Linux and macOS.
- Home shows the game's battle scene behind its panel once DRH is installed. The launcher reads it from the installed game, and ships none of the game's art itself.
- The other pages show it too, under a dark veil, through cards that let a little of it through.
- Home shows a progress bar while DRH is installed, updated, repaired or restored: it fills with the download, and runs along while the archive is checked and extracted.
- Versions shows that progress too, by its buttons, wherever the install was started: they wait for it.
- The main button of Home stands out more, and the sidebar has an icon for each page and marks the open one with a marker that slides to it.
- Buttons, pages, menus and dialogs fade from one state to the next in place of switching at once.
- Each status says what it means by its color: gold, from the frame of the game's icon, for what you have (an installed version, a mod of the Catalog you have, Home's "You are up to date"), orange for something to do or under way (a newer version, an update), red for what went wrong, gray for the rest ("Older", "Pre-release", "Unavailable"). Home's line under the main button follows it, and every error reads in the same red, which color-blind eyes also tell from the orange.
- Options refuses to save a pre-launch command whose program cannot be found, and a launch that fails on it says so: it only said "program not found", which read as if DRH itself were missing.
- A mod built for another version of DRH than yours shows it in yellow (`DRH 20`) rather than with an orange ⚠, which is left to what asks for an action: such a mod often keeps working, and right after a DRH release most mods built on the game's code showed one. Installing one no longer asks to confirm. If the last game failed it, its `⚠ failed` says it was built for another version, which may be why. `interpreted` and `mixed`, on a mod the game could not compile in whole or in part, are yellow too: they read as only slower, and such a mod often does not work.
- The Mods page loads the index at once when it has not changed: the launcher only asks whether it did, a few hundred bytes in place of the whole index.
- Settings starts with what you are most likely to change: Steam, the official game's notice and previews, then the storage folder and the download cache, which came first and in the middle.

### Fixed

- Checking for DRH updates no longer fails with "403 rate limit exceeded" on a connection that shares its internet address with many others, such as a mobile connection, a VPN, or a school or workplace network. The launcher reads the latest release from a file GitHub serves to anyone, and no longer from GitHub's API, which allows 60 requests an hour without an account, shared by everyone on the address. Installing a version picked on Versions does the same. Where the launcher still uses the API, for the list on Versions and the mods installed from their repository, the error says when to try again.
- On a system set to a light theme (Windows, macOS, a Linux desktop), or a Linux desktop that does not say its theme, the text fields, menus and scroll bars stay dark like the rest of the launcher: they followed the system's theme, and the fields showed light gray.
- What goes wrong on Versions, Settings or Options shows at the top of that page, in a banner with the button to open the logs, as on Mods, and on Versions one to try again: it only showed on Home, out of sight. Versions' failure to load releases was a line in the list, and the failure of an install started from it only showed on Home. A link that cannot be opened says so on the page it was clicked on. A field's error stays under the field, and is no longer repeated on Home.
- On Windows, the pre-launch command and the extra arguments keep their backslashes, as in `C:\Tools\wrapper.exe`: they were read as escapes and dropped, so a path only worked written with `/`. As on Windows itself, only backslashes before a quote escape it.
- An extra argument holding an apostrophe, such as `it's`, is read back as it was saved: it opened a quote that never closed, and Options refused to save again.

### For modders

- `--submit-mod` prints, beside the link that opens the pull request, the `gh pr create` command that opens it from a terminal with GitHub's CLI: an author, or an agent working for one, can do without the browser.
- `--pack-mod` writes a mod's text (`mod.json`, `README.md`, `LICENSE`, `src/`) with LF line ends, whatever they are on disk: the same commit gives the same zip on Windows and in the release workflow. `Resources/` is packed as it is.
- `--submit-mod` and the index's check refuse a zip whose text holds Windows line ends (CRLF), which `--pack-mod` no longer writes: a version's diff then shows what changed, and not every line of a file whose line ends did.
- `--check-mod` and the index's check note what a mod's code names beyond the game: the network, what starts a program, the player's system, paths outside its own folder, server requests of its own and the session token, what makes a hero attack, the keyboard listened to or input events made, and what hides a name from this reading (a class built from its name, a method called by its name). The index's check says which of these are new in the version. It is a first pass by the words of the code: what a mod does through the game's own methods is not noted, and no note does not mean the code reaches nothing.
- `--check-mod` and the index's check note the files that use `@:privateAccess`, and the programs, scripts and archives under `Resources/`, by their name or their first bytes.
