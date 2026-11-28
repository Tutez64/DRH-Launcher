//! `--check-mod`: what a mod's folder must hold, checked without the game.
//! The index CI runs the same checks on an extracted zip.

use std::fs;
use std::path::{Path, PathBuf};

use super::manifest::{Manifest, id_from_name};
use super::reach::Reach;
use super::readme;
use super::release_zip::named;
use super::sources::{self, Scan};

/// Values `DRH-Mods-Template` ships with, which a mod must replace.
const TEMPLATE_ID: &str = "my_mod";
const TEMPLATE_NAME: &str = "My Mod";
const TEMPLATE_DESCRIPTION: &str = "What the mod does, in one line.";
const TEMPLATE_README: &str =
    "What the mod does and how to use it: the launcher shows this part on the mod's page.";

/// A mod that passed: its manifest, what its README shows, and what it is
/// reminded of without failing.
pub struct CheckedMod {
    pub manifest: Manifest,
    pub shown_readme: String,
    pub notes: Vec<String>,
    /// The other mods its code names that `dependencies` does not list.
    pub named_mods: Vec<String>,
    /// What its code names beyond the game: [`reach::notes`] says it, alone
    /// or against what another version named.
    pub reach: Vec<Reach>,
}

pub fn check_mod(dir: &Path) -> Result<CheckedMod, Vec<String>> {
    let mut problems = Vec::new();

    let manifest = match fs::read_to_string(dir.join("mod.json")) {
        Ok(text) => {
            let parsed = Manifest::parse(&text);
            problems.extend(parsed.as_ref().err().cloned().unwrap_or_default());
            check_template_values(&text, &mut problems);
            parsed.ok()
        }
        Err(error) => {
            problems.push(format!("mod.json: cannot be read: {error}"));
            None
        }
    };

    let shown_readme = match fs::read_to_string(dir.join("README.md")) {
        Ok(text) => match readme::shown(&text) {
            Ok(shown) => {
                if shown.chars().count() > readme::MAX_SHOWN_CHARS {
                    problems.push(format!(
                        "README.md: what it shows is longer than {} characters",
                        readme::MAX_SHOWN_CHARS
                    ));
                }
                if shown.contains(TEMPLATE_README) {
                    problems.push(
                        "README.md: its shown zone still has the template's sentence".to_string(),
                    );
                }
                shown
            }
            Err(reason) => {
                problems.push(format!("README.md: {reason}"));
                String::new()
            }
        },
        Err(error) => {
            problems.push(format!("README.md: cannot be read: {error}"));
            String::new()
        }
    };

    match fs::read_to_string(dir.join("LICENSE")) {
        Ok(text) if !text.trim().is_empty() => {}
        Ok(_) => problems.push("LICENSE: is empty".to_string()),
        Err(error) => problems.push(format!("LICENSE: cannot be read: {error}")),
    }

    let mut code_notes = Vec::new();
    let mut named_mods = Vec::new();
    let mut reach = Vec::new();
    if let Some(manifest) = &manifest {
        let scan = check_sources(dir, manifest, &mut problems, &mut code_notes);
        named_mods = scan.named_mods;
        reach = scan.reach;
    }
    code_notes.extend(resource_note(dir));

    match manifest {
        Some(manifest) if problems.is_empty() => {
            let notes = id_note(&manifest).into_iter().chain(code_notes).collect();
            Ok(CheckedMod {
                manifest,
                shown_readme,
                notes,
                named_mods,
                reach,
            })
        }
        _ => Err(problems),
    }
}

/// An id is the one its name gives, and stays so: said when it is another,
/// never refused, since some names give none and a reviewer may accept one.
fn id_note(manifest: &Manifest) -> Option<String> {
    let given = id_from_name(&manifest.name)?;
    (given != manifest.id).then(|| {
        format!(
            "mod.json: id {} is not the one its name gives ({given})",
            manifest.id
        )
    })
}

/// Read from the raw file, so they are reported even when other fields fail.
fn check_template_values(text: &str, problems: &mut Vec<String>) {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(text) else {
        return;
    };
    for (key, template) in [
        ("id", TEMPLATE_ID),
        ("name", TEMPLATE_NAME),
        ("description", TEMPLATE_DESCRIPTION),
    ] {
        if fields.get(key).and_then(|value| value.as_str()) == Some(template) {
            problems.push(format!("mod.json: {key} is still the template's"));
        }
    }
}

/// Every file under `src/` is a `.hx` that declares the package of its
/// folder and holds no character a reviewer cannot read, there is no
/// `import.hx`, and the entry's module exists; then what the code says
/// ([`sources::scan`]), whose problems and notes are added to these.
fn check_sources(
    dir: &Path,
    manifest: &Manifest,
    problems: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Scan {
    let src = dir.join("src");
    let entry = src.join(format!("{}.hx", manifest.entry));
    if !entry.is_file() {
        problems.push(format!(
            "mod.json: entry {}: src/{}.hx not found",
            manifest.entry, manifest.entry
        ));
    }
    let mut files = Vec::new();
    if let Err(error) = collect_files(&src, &mut files) {
        problems.push(format!("src: cannot be read: {error}"));
        return Scan::default();
    }
    let mut read = Vec::new();
    for file in files {
        let relative = file.strip_prefix(dir).unwrap_or(&file);
        let shown = relative.to_string_lossy().replace('\\', "/");
        let folders: Vec<String> = file
            .strip_prefix(&src)
            .unwrap_or(&file)
            .parent()
            .into_iter()
            .flat_map(|parent| parent.iter())
            .map(|part| part.to_string_lossy().into_owned())
            .collect();
        if let Some(folder) = folders.iter().find(|folder| !valid_package_part(folder)) {
            problems.push(format!(
                "{shown}: folder {folder} is not a package name (a-z or _ first, then letters, digits and _)"
            ));
            continue;
        }
        if file.file_name().is_some_and(|name| name == "import.hx") {
            problems.push(format!(
                "{shown}: import.hx is not supported; each file lists its imports"
            ));
            continue;
        }
        // The game compiles the `.hx` files and nothing else. Another file
        // has no use there, and its name may be a `.hx` one once on Windows,
        // which drops a final dot or space and reads `Evil.hx::$DATA` as
        // `Evil.hx`: a source the checks and the reviewer took for none.
        if file.extension().is_none_or(|extension| extension != "hx") {
            problems.push(format!("{shown}: only .hx files go under src/"));
            continue;
        }
        let expected = std::iter::once(format!("mods.{}", manifest.id))
            .chain(folders)
            .collect::<Vec<_>>()
            .join(".");
        match fs::read_to_string(&file) {
            Ok(text) => {
                if let Some((line, character)) = unseen_character(&text) {
                    problems.push(format!(
                        "{shown}:{line}: holds the character U+{:04X}, which is not seen when the code is read: write it as an escape in a string (\\u{{{:04X}}})",
                        character as u32, character as u32
                    ));
                }
                match declared_package(&text) {
                    Some(package) if package == expected => {}
                    Some(package) => problems.push(format!(
                        "{shown}: declares package {package}, its folder is {expected}"
                    )),
                    None => problems.push(format!("{shown}: must start with package {expected};")),
                }
                read.push((shown, text));
            }
            Err(error) => problems.push(format!("{shown}: cannot be read: {error}")),
        }
    }
    let mut scan = sources::scan(&read, manifest);
    problems.append(&mut scan.problems);
    notes.append(&mut scan.notes);
    scan
}

/// What a system runs, by its name or by its first bytes whatever its name,
/// and the archives, which hold files no diff shows.
const RUN_BY_A_SYSTEM: [&str; 40] = [
    "exe", "dll", "com", "scr", "msi", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse",
    "wsf", "wsh", "hta", "lnk", "reg", "sh", "bash", "zsh", "command", "so", "dylib", "ndll",
    "appimage", "apk", "jar", "py", "pyw", "rb", "pl", "php", "lua", "hx", "cppia", "n", "hl",
    "hxb", "app",
];
const ARCHIVES: [&str; 8] = ["zip", "7z", "rar", "gz", "tgz", "tar", "xz", "bz2"];

/// The files under `Resources/` that are programs, scripts or archives: the
/// game runs none, and a reviewer who reads the sources would not look there.
fn resource_note(dir: &Path) -> Option<String> {
    let resources = dir.join("Resources");
    let mut files = Vec::new();
    collect_files(&resources, &mut files).ok()?;
    let found: Vec<String> = files
        .iter()
        .filter(|file| {
            let extension = file
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            RUN_BY_A_SYSTEM.contains(&extension.as_str())
                || ARCHIVES.contains(&extension.as_str())
                || starts_as_a_program(file)
        })
        .map(|file| {
            file.strip_prefix(dir)
                .unwrap_or(file)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    (!found.is_empty()).then(|| {
        format!(
            "Resources holds programs, scripts or archives, which the game does not run: {}",
            named(&found)
        )
    })
}

/// Whether a file starts as a Windows, Linux or macOS program, a script with
/// its interpreter, or a zip.
fn starts_as_a_program(file: &Path) -> bool {
    let mut start = [0u8; 4];
    let read = fs::File::open(file)
        .and_then(|mut file| std::io::Read::read(&mut file, &mut start))
        .unwrap_or(0);
    let start = &start[..read];
    const STARTS: [&[u8]; 9] = [
        b"MZ",
        b"\x7fELF",
        b"#!",
        b"PK\x03\x04",
        b"\xfe\xed\xfa\xce",
        b"\xfe\xed\xfa\xcf",
        b"\xce\xfa\xed\xfe",
        b"\xcf\xfa\xed\xfe",
        b"\xca\xfe\xba\xbe",
    ];
    STARTS.iter().any(|magic| start.starts_with(magic))
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// The first character of a source that whoever reads it does not see, and
/// its line: a control character other than a tab or a line end, or one of
/// Unicode's that has no width or sets the direction of what follows. A NUL
/// is the end of the source for the game, while git takes the file for
/// binary and shows none of it in a diff; a direction mark shows code in
/// another order than the one it runs in. A byte order mark may start it.
fn unseen_character(source: &str) -> Option<(usize, char)> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut line = 1;
    for character in text.chars() {
        let unseen = match character {
            '\n' => {
                line += 1;
                false
            }
            '\t' | '\r' => false,
            '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => true,
            other => other.is_control(),
        };
        if unseen {
            return Some((line, character));
        }
    }
    None
}

fn valid_package_part(part: &str) -> bool {
    let mut bytes = part.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'_'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The path of the `package` declaration a module starts with, after
/// comments; `None` when it has none.
fn declared_package(source: &str) -> Option<String> {
    let mut rest = source.trim_start_matches('\u{feff}');
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("//") {
            rest = after.split_once('\n').map_or("", |(_, next)| next);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/")?.1;
        } else {
            break;
        }
    }
    let after = rest.strip_prefix("package")?;
    if !after.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let (path, _) = after.split_once(';')?;
    let path: String = path.split_whitespace().collect();
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn valid_mod() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "mod.json",
            r#"{"id":"some_mod","name":"Some Mod","description":"Does things.","version":"0.1.0","author":"me","api":"1.0","entry":"Main","uses":[]}"#,
        );
        write(
            dir.path(),
            "src/Main.hx",
            "// Entry.\npackage mods.some_mod;\n\nclass Main {}\n",
        );
        write(
            dir.path(),
            "src/ui/Panel.hx",
            "/* Panel */ package mods.some_mod.ui;\n",
        );
        write(
            dir.path(),
            "README.md",
            "# Some Mod\n<!-- drh:show -->\nDoes things.\n<!-- /drh:show -->\n",
        );
        write(dir.path(), "LICENSE", "GPL\n");
        dir
    }

    fn problems(dir: &Path) -> Vec<String> {
        check_mod(dir).err().unwrap_or_default()
    }

    #[test]
    fn accepts_a_valid_mod() {
        let dir = valid_mod();
        let checked = check_mod(dir.path()).unwrap();
        assert_eq!(checked.shown_readme, "Does things.");
        assert!(checked.notes.is_empty());
    }

    #[test]
    fn notes_an_id_its_name_does_not_give() {
        let dir = valid_mod();
        let manifest = fs::read_to_string(dir.path().join("mod.json")).unwrap();
        assert!(manifest.contains("\"Some Mod\""));
        write(
            dir.path(),
            "mod.json",
            &manifest.replace("\"Some Mod\"", "\"Ultimate Records\""),
        );
        let checked = check_mod(dir.path()).unwrap();
        assert_eq!(
            checked.notes,
            ["mod.json: id some_mod is not the one its name gives (ultimate_records)"]
        );
        // A name that gives no id has nothing to be compared with.
        write(
            dir.path(),
            "mod.json",
            &manifest.replace("\"Some Mod\"", "\"Café\""),
        );
        assert!(check_mod(dir.path()).unwrap().notes.is_empty());
    }

    #[test]
    fn package_must_match_the_folder() {
        let dir = valid_mod();
        write(dir.path(), "src/ui/Panel.hx", "package mods.some_mod;\n");
        write(dir.path(), "src/Other.hx", "class Other {}\n");
        write(dir.path(), "src/Bad-Folder/A.hx", "package x;\n");
        assert_eq!(
            problems(dir.path()),
            [
                "src/Bad-Folder/A.hx: folder Bad-Folder is not a package name (a-z or _ first, then letters, digits and _)",
                "src/Other.hx: must start with package mods.some_mod;",
                "src/ui/Panel.hx: declares package mods.some_mod, its folder is mods.some_mod.ui",
            ]
        );
    }

    #[test]
    fn only_sources_that_can_be_read_go_under_src() {
        let dir = valid_mod();
        write(dir.path(), "src/ui/.gitattributes", "*.hx -diff\n");
        // Not `Nul.hx`: on Windows that name is the NUL device, with any extension.
        write(
            dir.path(),
            "src/Zero.hx",
            "package mods.some_mod;\nclass Zero {}\n// \0\n",
        );
        write(
            dir.path(),
            "src/Turned.hx",
            "\u{feff}package mods.some_mod;\n\nvar a = \"\u{202e}\";\n",
        );
        assert_eq!(
            problems(dir.path()),
            [
                "src/Turned.hx:3: holds the character U+202E, which is not seen when the code is read: write it as an escape in a string (\\u{202E})",
                "src/Zero.hx:3: holds the character U+0000, which is not seen when the code is read: write it as an escape in a string (\\u{0000})",
                "src/ui/.gitattributes: only .hx files go under src/",
            ]
        );
        // Windows drops the dot as it writes the file, which leaves a plain Evil.hx.
        #[cfg(not(windows))]
        {
            write(dir.path(), "src/Evil.hx.", "package mods.some_mod;\n");
            assert!(
                problems(dir.path())
                    .contains(&"src/Evil.hx.: only .hx files go under src/".to_string())
            );
        }
        assert_eq!(unseen_character("\u{feff}a\tb\r\nc\n"), None);
        assert_eq!(unseen_character("a\nb\u{200b}"), Some((2, '\u{200b}')));
    }

    #[test]
    fn refuses_import_hx_and_a_missing_entry() {
        let dir = valid_mod();
        write(dir.path(), "src/import.hx", "import mods.api.Mod;\n");
        fs::remove_file(dir.path().join("src/Main.hx")).unwrap();
        assert_eq!(
            problems(dir.path()),
            [
                "mod.json: entry Main: src/Main.hx not found",
                "src/import.hx: import.hx is not supported; each file lists its imports",
            ]
        );
    }

    #[test]
    fn refuses_template_values_and_an_empty_license() {
        let dir = valid_mod();
        write(
            dir.path(),
            "mod.json",
            r#"{"id":"my_mod","name":"My Mod","description":"What the mod does, in one line.","version":"0.1.0","author":"","api":"1.0","entry":"Main","uses":[]}"#,
        );
        write(dir.path(), "src/Main.hx", "package mods.my_mod;\n");
        fs::remove_dir_all(dir.path().join("src/ui")).unwrap();
        write(
            dir.path(),
            "README.md",
            &format!("<!-- drh:show -->\n{TEMPLATE_README}\n<!-- /drh:show -->"),
        );
        write(dir.path(), "LICENSE", "\n");
        assert_eq!(
            problems(dir.path()),
            [
                "mod.json: author is required",
                "mod.json: id is still the template's",
                "mod.json: name is still the template's",
                "mod.json: description is still the template's",
                "README.md: its shown zone still has the template's sentence",
                "LICENSE: is empty",
            ]
        );
    }

    #[test]
    fn reads_package_declarations() {
        assert_eq!(declared_package("package a.b;").as_deref(), Some("a.b"));
        assert_eq!(
            declared_package("\u{feff}// x\n/* y */\npackage  a . b ;").as_deref(),
            Some("a.b")
        );
        assert_eq!(declared_package("packages a;"), None);
        assert_eq!(declared_package("import a;\npackage a;"), None);
    }
}
