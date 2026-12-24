Working changelog for the next release. Update it as work lands.
The release workflow puts these sections, as the tag has them, in the GitHub release notes under `Changelog`; empty sections and bullets are left out. Edit a release's draft there to change them.
In each section, what matters to the most players comes first. What only people making mods will use goes under `For modders`.

### Added

- A right click on a mod, in Installed or Catalog, offers what its page does: install, enable or disable, update, uninstall, open its repository or its folder.
- A mod of the catalog can be shared: `Copy link`, on its page or with a right click, copies the address of its page on the new website.
- Help, on Home, and Settings > About link to the new website, drhlauncher.com. `Make your own mod` opens its guide.

### Improved

- The log viewer's right-click menu has the launcher's own look, in place of the system's.
- The Mods page opens faster the first time, 28 ms in place of 76 in a measure: its symbols (⚠, the load order's arrows, a banner's ✕) are drawn by the launcher rather than looked up in the system's fonts, which also makes them look the same on every system.

### Fixed

- An update, a reinstall or a restore is no longer blocked by what an earlier one left behind, interrupted or unable to delete the version it replaced: every try stopped at `Installing files...`.
- A failed install always says why, on screen and in the log.
- With previews off, installing an older release over a DRH preview keeps the latest release ready to restore, and removes the preview: the preview took its place. When a preview's release comes out, the release before it also stays the one to restore.
- Versions shows which versions are installed as soon as one is installed, updated or restored, without Refresh, which asked GitHub for the whole list again.
- Turning DRH previews on or off offers the version it asks for: after going from a preview to the release, or back, Home said it was skipped until a newer one came out.

### For modders

- `--submit-mod <dir> --gh` is for an author, or an agent working for one, who opens the pull request with GitHub's CLI: it opens no page in the browser, neither the pull request's nor the fork's, and prints the `gh pr create` command with the index's pull request template, which says that opening the pull request publishes its entries under CC BY 4.0. The page shows that text, the command does not. Without `--gh`, `--submit-mod` no longer prints the command.