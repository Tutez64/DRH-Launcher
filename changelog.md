Working changelog for the next release. Update it as work lands.
The release workflow puts these sections, as the tag has them, in the GitHub release notes under `Changelog`; empty sections and bullets are left out. Edit a release's draft there to change them.
In each section, what matters to the most players comes first. What only people making mods will use goes under `For modders`.

### Added

- A right click on a mod, in Installed or Catalog, offers what its page does: install, enable or disable, update, uninstall, open its repository or its folder.
- `Copy link`, on the page of a mod of the catalog or with a right click, copies the address of its page on the new website, to share it.
- Help, on Home, and Settings > About link to that website, drhlauncher.com, and `Make your own mod` opens its guide.

### Improved

- The Mods page opens faster the first time, 28 ms in place of 76 in a measure, and its symbols look the same on every system.
- The log viewer's right-click menu has the launcher's own look, in place of the system's.

### Fixed

- An update, a reinstall or a restore no longer stops at `Installing files...` on what an earlier one left behind.
- A failed install always says why, on screen and in the log.
- With previews off, installing an older release over a DRH preview keeps the latest release ready to restore: the preview took its place. When a preview's release comes out, the release before it stays the one to restore.
- Versions shows what is installed right after an install, an update or a restore, without Refresh.
- After DRH previews are turned on or off, Home offers the right version: it could say that it was skipped.

### For modders

- `--submit-mod <dir> --gh` is for who opens the pull request with GitHub's CLI: it opens no page in the browser, and prints the `gh pr create` command with the index's template, which says that opening it publishes its entries under CC BY 4.0. Without `--gh`, the command is no longer printed.
