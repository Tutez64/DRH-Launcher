Working changelog for the next release. Update it as work lands.
The release workflow puts these sections, as the tag has them, in the GitHub release notes under `Changelog`; empty sections and bullets are left out. Edit a release's draft there to change them.
In each section, what matters to the most players comes first. What only people making mods will use goes under `For modders`.

### Added

- 

### Improved

- The Mods page opens faster the first time, 28 ms in place of 76 in a measure: its symbols (⚠, the load order's arrows, a banner's ✕) are drawn by the launcher rather than looked up in the system's fonts, which also makes them look the same on every system.

### Fixed

- With previews off, installing an older release over a DRH preview keeps the latest release ready to restore, and removes the preview: the preview took its place. When a preview's release comes out, the release before it also stays the one to restore.
- Versions shows which versions are installed as soon as one is installed, updated or restored, without Refresh, which asked GitHub for the whole list again.
- Turning DRH previews on or off offers the version it asks for: after going from a preview to the release, or back, Home said it was skipped until a newer one came out.

### For modders

- `--submit-mod <dir> --no-browser` opens no page in the browser, neither the pull request's nor the fork's: it only prints them, with the `gh pr create` command that opens the pull request, for an author or an agent working from a terminal.
- `--submit-mod` prints the index's pull request template, which says that opening the pull request publishes its entries under CC BY 4.0: the page that opens it shows that text, the `gh pr create` command it prints does not.