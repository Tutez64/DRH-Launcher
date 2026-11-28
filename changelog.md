Working changelog for the next release. Update it as work lands.
At tag time, copy these sections into the GitHub release notes under `Changelog`.
In each section, what matters to the most players comes first. What only people making mods will use goes under `For modders`.

### For modders

- `--pack-mod` writes a mod's text (`mod.json`, `README.md`, `LICENSE`, `src/`) with LF line ends, whatever they are on disk: the same commit gives the same zip on Windows and in the release workflow. `Resources/` is packed as it is.
- `--submit-mod` and the index's check refuse a zip whose text holds Windows line ends (CRLF), which `--pack-mod` no longer writes: a version's diff then shows what changed, and not every line of a file whose line ends did.
