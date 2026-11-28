//! What a mod's code names beyond the game: the network, the system, files
//! elsewhere, the server, the keyboard. A first pass for whoever reviews the
//! mod, by the words of its code: it finds what is named, never what is
//! done. Code reaches the same things through the game's own methods, or by a
//! name it builds, and none of that is read here. What hides a name from this
//! reading (a class built from its name, a method called by its name) is
//! therefore noted as well, and no note never means that the code reaches
//! nothing.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::sources::{Lexed, find_all, find_word, is_ident, lex, line_of, skip_space};

/// What a name gives its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Network,
    Program,
    System,
    Paths,
    Removes,
    Server,
    Sends,
    Token,
    Attacks,
    Keyboard,
    Input,
    Classes,
    ByName,
    Macro,
    Private,
}

/// One name of the code, where it first stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    pub kind: Kind,
    pub name: String,
    pub shown: String,
    pub line: usize,
}

/// How many names a note lists before it counts the others.
const NAMED: usize = 8;

/// A name made of what the code builds when it runs.
const AT_RUN_TIME: &str = "a name made at run time";

/// Names that stand alone in the code, or with a `.` inside.
const NAMES: [(Kind, &[&str]); 10] = [
    (
        Kind::Network,
        &[
            "haxe.Http",
            "sys.net",
            "sys.ssl",
            "lime.net",
            "URLLoader",
            "URLRequest",
            "URLStream",
            "Socket",
            "XMLSocket",
            "SecureSocket",
            "WebSocket",
            "HTTPRequest",
            "NetConnection",
            "navigateToURL",
            "sendToURL",
            "openURL",
            "getURL",
        ],
    ),
    (
        Kind::Program,
        &[
            "Sys.command",
            "sys.io.Process",
            "cpp.Lib",
            "CFFI",
            "__cpp__",
            "__global__",
            "openFile",
            "Sys.exit",
            "System.exit",
        ],
    ),
    (
        Kind::System,
        &[
            "Sys.getEnv",
            "Sys.putEnv",
            "Sys.environment",
            "Sys.programPath",
            "Sys.executablePath",
            "Sys.getCwd",
            "Sys.setCwd",
            "Sys.args",
            "userDirectory",
            "documentsDirectory",
            "desktopDirectory",
            "applicationDirectory",
            "applicationStorageDirectory",
            "Clipboard",
            "SharedObject",
            "FileDialog",
            "FileReference",
        ],
    ),
    (
        Kind::Removes,
        &["deleteFile", "deleteDirectory", "FileSystem.rename"],
    ),
    (Kind::Sends, &["sendChat", "sendpacket", "DcNetworkPacket"]),
    (
        Kind::Attacks,
        &[
            "onWeaponDown",
            "onWeaponUp",
            "queueAttack",
            "sendChoreography",
            "sendStopChoreography",
        ],
    ),
    (
        Kind::Token,
        &[
            "validationToken",
            "mValidationToken",
            "mSteamWebApiAuthTicket",
        ],
    ),
    (
        Kind::Keyboard,
        &[".onKeyDown.add", ".onKeyUp.add", ".onTextInput.add"],
    ),
    (
        Kind::ByName,
        &[
            "Reflect.callMethod",
            "Type.createInstance",
            "Type.createEmptyInstance",
            "untyped",
        ],
    ),
    (
        Kind::Macro,
        &[
            "haxe.macro",
            "macro",
            "@:build",
            "@:autoBuild",
            "@:genericBuild",
        ],
    ),
];

/// The events a mod has no reason to make: the player's own input.
const INPUT_EVENTS: [&str; 4] = ["KeyboardEvent", "MouseEvent", "TextEvent", "TouchEvent"];

/// What the sources of the mod in `dir` name; unread files give nothing.
pub fn of_dir(dir: &Path) -> Vec<Reach> {
    let mut files = Vec::new();
    collect(dir, &dir.join("src"), &mut files);
    files.sort();
    let lexed: Vec<(String, Lexed)> = files
        .into_iter()
        .map(|(shown, text)| (shown, lex(&text)))
        .collect();
    let lexed: Vec<(&str, &Lexed)> = lexed
        .iter()
        .map(|(shown, lexed)| (shown.as_str(), lexed))
        .collect();
    find(&lexed)
}

fn collect(base: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            collect(base, &path, files);
        } else if path.extension().is_some_and(|extension| extension == "hx")
            && let Ok(bytes) = fs::read(&path)
        {
            let shown = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push((shown, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

/// What `files` name, each name once, where it first stands.
pub(super) fn find(files: &[(&str, &Lexed)]) -> Vec<Reach> {
    let mut found: BTreeMap<(Kind, String), (String, usize)> = BTreeMap::new();
    for (shown, lexed) in files {
        let mut add = |kind: Kind, name: String, offset: usize| {
            found
                .entry((kind, name))
                .or_insert_with(|| (shown.to_string(), line_of(&lexed.code, offset)));
        };
        let code = &lexed.code;
        for (kind, names) in NAMES {
            for name in names {
                if let Some(at) = find_name(code, name).next() {
                    add(kind, name.to_string(), at);
                }
            }
        }
        for (offset, text) in &lexed.strings {
            if web_address(text) {
                add(Kind::Network, quoted(text), *offset);
            } else if path_elsewhere(text) {
                add(Kind::Paths, quoted(text), *offset);
            }
        }
        for (word, kind) in [
            ("resolveClass", Kind::Classes),
            ("resolveEnum", Kind::Classes),
            ("getFunction", Kind::Server),
        ] {
            for at in find_word(code, word) {
                let owner = if kind == Kind::Server {
                    "JSONRPCService"
                } else {
                    "Type"
                };
                if !follows(code, at, owner) {
                    continue;
                }
                match first_literal(lexed, at + word.len()) {
                    // Another mod's class is what `sources` reads.
                    Some(name) if kind == Kind::Classes && name.starts_with("mods.") => {}
                    Some(name) => add(kind, name.to_string(), at),
                    None => add(kind, AT_RUN_TIME.to_string(), at),
                }
            }
        }
        for at in find_word(code, "addEventListener") {
            let open = skip_space(code, at + "addEventListener".len());
            if code.get(open) != Some(&b'(') {
                continue;
            }
            let first = skip_space(code, open + 1);
            if code[first..].starts_with(b"KeyboardEvent.") {
                let end = code[first..]
                    .iter()
                    .position(|&byte| !is_ident(byte) && byte != b'.')
                    .map_or(code.len(), |i| first + i);
                add(
                    Kind::Keyboard,
                    String::from_utf8_lossy(&code[first..end]).into_owned(),
                    at,
                );
            } else if let Some(name) = first_literal(lexed, at + "addEventListener".len())
                && matches!(name, "keyDown" | "keyUp" | "textInput")
            {
                add(Kind::Keyboard, quoted(name), at);
            }
        }
        for at in find_word(code, "new") {
            let from = skip_space(code, at + "new".len());
            let end = code[from..]
                .iter()
                .position(|&byte| !is_ident(byte) && byte != b'.')
                .map_or(code.len(), |i| from + i);
            let class = String::from_utf8_lossy(&code[from..end]);
            let class = class.rsplit('.').next().unwrap_or_default();
            if INPUT_EVENTS.contains(&class) {
                add(Kind::Input, class.to_string(), at);
            }
        }
        let private: Vec<usize> = find_all(code, b"@:privateAccess").collect();
        if let Some(&first) = private.first() {
            let whole = private.iter().any(|&at| on_a_type(code, at));
            let name = format!(
                "{shown} ({}{})",
                private.len(),
                if whole { ", a whole class" } else { "" }
            );
            add(Kind::Private, name, first);
        }
    }
    found
        .into_iter()
        .map(|((kind, name), (shown, line))| Reach {
            kind,
            name,
            shown,
            line,
        })
        .collect()
}

/// Where `name` stands as a name of its own, not inside a longer one. A
/// package path (`sys.net`) is not the member of something else
/// (`x.sys.net`); a class is the same one behind its package
/// (`flash.net.URLLoader`), and a name given with its `.` is a member.
fn find_name<'a>(code: &'a [u8], name: &'a str) -> impl Iterator<Item = usize> + 'a {
    let package = name.contains('.') && name.as_bytes()[0].is_ascii_lowercase();
    let member = name.starts_with('.');
    find_all(code, name.as_bytes()).filter(move |&at| {
        let before = at.checked_sub(1).map(|i| code[i]);
        let after = code.get(at + name.len()).copied();
        let inside = (!member && before.is_some_and(is_ident)) || after.is_some_and(is_ident);
        !(inside || package && before == Some(b'.'))
    })
}

/// Whether the name at `at` is `owner`'s: `owner.name`, or `name` alone
/// where `owner` is imported or named in the file.
fn follows(code: &[u8], at: usize, owner: &str) -> bool {
    let before = code[..at].trim_ascii_end();
    match before.strip_suffix(b".") {
        Some(rest) => rest.trim_ascii_end().ends_with(owner.as_bytes()),
        None => find_word(code, owner).next().is_some(),
    }
}

/// The literal that is the first argument of the call opened after `from`,
/// and all of it: `("Name", …)`, not `("Na" + me)`.
fn first_literal(lexed: &Lexed, from: usize) -> Option<&str> {
    let code = &lexed.code;
    let open = skip_space(code, from);
    let quote = skip_space(code, open + 1);
    if code.get(open) != Some(&b'(') || !matches!(code.get(quote), Some(b'"' | b'\'')) {
        return None;
    }
    let (_, text) = lexed
        .strings
        .iter()
        .find(|(offset, _)| *offset == quote + 1)?;
    let after = skip_space(code, quote + 1 + text.len() + 1);
    matches!(code.get(after), Some(b',' | b')')).then_some(text.as_str())
}

/// Whether the `@:privateAccess` at `at` is on a type, and so on all its code.
fn on_a_type(code: &[u8], at: usize) -> bool {
    let rest = String::from_utf8_lossy(&code[at + "@:privateAccess".len()..]);
    rest.split_whitespace()
        .find(|word| !(word.starts_with('@') || matches!(*word, "private" | "final" | "extern")))
        .is_some_and(|word| matches!(word, "class" | "abstract" | "interface" | "enum"))
}

fn web_address(text: &str) -> bool {
    let text = text.trim_start().to_ascii_lowercase();
    ["http://", "https://", "ws://", "wss://", "ftp://"]
        .iter()
        .any(|scheme| text.starts_with(scheme))
}

/// A literal that is a path to somewhere else than a file of the folder it
/// is added to: one that climbs (`..`), starts from the system (`C:\`, `~`,
/// `%APPDATA%`), or goes through a folder (`/Downloads/log.txt`,
/// `/other_mod/data.json`). `"/session.json"`, added to `context.data`, and
/// the game's `Resources/…` are not.
fn path_elsewhere(text: &str) -> bool {
    let text = unescaped(text);
    let text = text.trim();
    if text.is_empty() || text.contains('\n') || text.starts_with("//") {
        return false;
    }
    let parts: Vec<&str> = text
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts.contains(&"..") && text.contains(['/', '\\']) {
        return true;
    }
    let bytes = text.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    let variable = text.strip_prefix('%').is_some_and(|rest| {
        rest.split_once('%')
            .is_some_and(|(name, _)| !name.is_empty() && name.bytes().all(is_ident))
    });
    let from_system = drive || text.starts_with("~/") || text.starts_with("~\\") || variable;
    let rooted = text.starts_with(['/', '\\']) || text.starts_with("./");
    let named = |part: &&str| {
        part.chars().any(char::is_alphanumeric) && !part.contains(char::is_whitespace)
    };
    // The game's own art, read from its folder.
    let in_the_game = parts.first() == Some(&"Resources");
    (from_system && parts.len() >= 2)
        || (rooted && parts.len() >= 2 && parts.iter().all(named) && !in_the_game)
}

/// A literal as the text it gives: `\\\\` is a `\\`, and what another
/// escape gives (a line end, a no-break space) is no part of a path.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('u') => {
                out.push(' ');
                // `\\u00A0` or `\\u{A0}`: its digits are not text either.
                let rest = chars.as_str();
                let digits = match rest.strip_prefix('{') {
                    Some(inside) => inside.find('}').map_or(rest.len(), |end| end + 2),
                    None => rest.len().min(4),
                };
                chars = rest[digits..].chars();
            }
            Some(_) | None => out.push(' '),
        }
    }
    out
}

fn quoted(text: &str) -> String {
    let text = text.trim();
    let mut shown: String = text.chars().take(60).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    format!("\"{shown}\"")
}

/// The notes of `new`, one a kind. With `previous`, what the last indexed
/// version named, each says what this version names that it did not.
pub fn notes(new: &[Reach], previous: Option<&[Reach]>) -> Vec<String> {
    let mut kinds: BTreeMap<Kind, Vec<&Reach>> = BTreeMap::new();
    for reach in new {
        kinds.entry(reach.kind).or_default().push(reach);
    }
    let mut notes: Vec<(String, usize, String)> = kinds
        .into_iter()
        .map(|(kind, reaches)| {
            let first = reaches
                .iter()
                .min_by_key(|reach| (&reach.shown, reach.line))
                .expect("a kind has a name");
            let names: Vec<String> = reaches.iter().map(|reach| reach.name.clone()).collect();
            let added: Vec<String> = match previous {
                // A file's count of `@:privateAccess` is not a name to compare.
                Some(previous) if kind != Kind::Private => reaches
                    .iter()
                    .filter(|reach| {
                        !previous
                            .iter()
                            .any(|old| old.kind == kind && old.name == reach.name)
                    })
                    .map(|reach| reach.name.clone())
                    .collect(),
                _ => Vec::new(),
            };
            let new_here = if added.is_empty() {
                String::new()
            } else if added.len() == names.len() {
                " (new in this version)".to_string()
            } else {
                format!(" (new in this version: {})", listed(&added))
            };
            (
                first.shown.clone(),
                first.line,
                format!("{}{new_here}", said(kind, &listed(&names))),
            )
        })
        .collect();
    notes.sort();
    notes
        .into_iter()
        .map(|(shown, line, text)| format!("{shown}:{line}: {text}"))
        .collect()
}

fn listed(names: &[String]) -> String {
    let shown = names
        .iter()
        .take(NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

fn said(kind: Kind, names: &str) -> String {
    match kind {
        Kind::Network => format!("names the network: {names}"),
        Kind::Program => format!("names what starts a program or loads native code: {names}"),
        Kind::System => format!("names the player's system: {names}"),
        Kind::Paths => format!("names paths beyond a file of its own folder: {names}"),
        Kind::Removes => format!("names what deletes or renames files: {names}"),
        Kind::Server => format!(
            "sends the server requests of its own, beside those the game's methods send for it: {names}"
        ),
        Kind::Sends => format!("names what sends to the game server: {names}"),
        Kind::Token => format!("names the account's session token: {names}"),
        Kind::Attacks => format!("names what makes a hero attack: {names}"),
        Kind::Keyboard => format!(
            "listens to the keyboard itself, where context.keys and context.onKeyDown are the api's way: {names}"
        ),
        Kind::Input => format!("makes input events itself: {names}"),
        Kind::Classes => {
            format!("builds classes from their names, which this reading does not follow: {names}")
        }
        Kind::ByName => {
            format!("reaches members by their names, which this reading does not follow: {names}")
        }
        Kind::Macro => format!("names code that runs when the mod is compiled: {names}"),
        Kind::Private => format!(
            "reads private members (@:privateAccess), which change without notice, the api's as the game's: {names}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reach_of(files: &[(&str, &str)]) -> Vec<Reach> {
        let lexed: Vec<(&str, Lexed)> = files
            .iter()
            .map(|(shown, text)| (*shown, lex(text)))
            .collect();
        let lexed: Vec<(&str, &Lexed)> =
            lexed.iter().map(|(shown, lexed)| (*shown, lexed)).collect();
        find(&lexed)
    }

    fn notes_of(text: &str) -> Vec<String> {
        notes(&reach_of(&[("src/Main.hx", text)]), None)
    }

    #[test]
    fn notes_what_the_code_names_and_nothing_in_comments_or_plain_text() {
        assert!(
            notes_of(
                "// new haxe.Http(url); Sys.command\nvar s = \"Sys.getEnv and URLLoader\";\nvar path = ctx.data + \"/session.json\";\nvar art = \"Resources/Art2D/UI/db_UI_town.swf\";\nvar label = \"N/A\";\nfacade.dbAccountInfo.SocketPingMilsecs;\nctx.onKeyDown(key);\n"
            )
            .is_empty()
        );
        assert_eq!(
            notes_of(
                "import haxe.Http;\nvar l = new flash.net.URLLoader();\nvar u = \"https://example.org/x\";\nSys.command(\"calc\");\nvar h = Sys.getEnv(\"HOME\");\nsys.FileSystem.deleteFile(p);\n"
            ),
            [
                "src/Main.hx:1: names the network: \"https://example.org/x\", URLLoader, haxe.Http",
                "src/Main.hx:4: names what starts a program or loads native code: Sys.command",
                "src/Main.hx:5: names the player's system: Sys.getEnv",
                "src/Main.hx:6: names what deletes or renames files: deleteFile",
            ]
        );
    }

    #[test]
    fn notes_paths_that_leave_the_folder_they_are_added_to() {
        assert_eq!(
            notes_of(
                "var a = home + \"/Downloads/friend_buffs_log.txt\";\nvar b = parent + \"/online_tracker/activity_history.json\";\nvar c = ctx.data + \"/../party_time/party.json\";\nvar d = \"C:\\\\Users\\\\me\";\nvar e = \"/proc/cpuinfo\";\nvar f = ctx.data + \"/lite-ui.json\";\nvar g = \"Next / Restart\";\nvar h = \" / \";\nvar i = \"\\n\\n\";\nvar j = \"\\u00A0\\u00A0Never\";\nvar k = dir + \"/Resources/Glyphs/Arrow.png\";\nvar l = name + \"..\";\n"
            ),
            [
                "src/Main.hx:1: names paths beyond a file of its own folder: \"/../party_time/party.json\", \"/Downloads/friend_buffs_log.txt\", \"/online_tracker/activity_history.json\", \"/proc/cpuinfo\", \"C:\\\\Users\\\\me\""
            ]
        );
    }

    #[test]
    fn notes_the_server_calls_and_what_hides_a_name() {
        assert_eq!(
            notes_of(
                "import brain.jsonRPC.JSONRPCService;\nvar rpc = JSONRPCService.getFunction(\"DRFriendRequest\", facade.rpcRoot + \"friendrequests\");\nrpc(info.id, facade.validationToken);\nvar other = JSONRPCService.getFunction(name, root);\nvar sys:Dynamic = Type.resolveClass(\"Sys\");\nvar file = Type.resolveClass(\"sys.io.\" + \"File\");\nvar theirs = Type.resolveClass(\"mods.other.Main\");\nReflect.callMethod(sys, Reflect.field(sys, \"getEnv\"), [\"HOME\"]);\nfacade.sendChat(\"hi\");\nattack.onWeaponDown(slot, false);\nReflect.setField(data, key, value);\n"
            ),
            [
                "src/Main.hx:2: sends the server requests of its own, beside those the game's methods send for it: DRFriendRequest, a name made at run time",
                "src/Main.hx:3: names the account's session token: validationToken",
                "src/Main.hx:5: builds classes from their names, which this reading does not follow: Sys, a name made at run time",
                "src/Main.hx:8: reaches members by their names, which this reading does not follow: Reflect.callMethod",
                "src/Main.hx:9: names what sends to the game server: sendChat",
                "src/Main.hx:10: names what makes a hero attack: onWeaponDown",
            ]
        );
    }

    #[test]
    fn notes_the_keyboard_and_the_input_a_mod_makes() {
        assert_eq!(
            notes_of(
                "stage.addEventListener(KeyboardEvent.KEY_DOWN, onKey, true, 2000);\nstage.addEventListener( 'keyUp', onKey);\nwindow.onKeyDown.add(onLimeKey);\nctx.onKeyDown(key);\nvar date = \"%d/%m/%Y\";\nstage.addEventListener(Event.ENTER_FRAME, frame);\nstage.dispatchEvent(new KeyboardEvent(type, true, false, ch, code));\nvar e = new openfl.events.MouseEvent(\"click\");\nvar f = new Event(\"x\");\n"
            ),
            [
                "src/Main.hx:1: listens to the keyboard itself, where context.keys and context.onKeyDown are the api's way: \"keyUp\", .onKeyDown.add, KeyboardEvent.KEY_DOWN",
                "src/Main.hx:7: makes input events itself: KeyboardEvent, MouseEvent",
            ]
        );
    }

    #[test]
    fn notes_private_access_by_file() {
        let files = [
            (
                "src/Main.hx",
                "package mods.m;\n@:privateAccess\nclass Main extends Mod {}\n",
            ),
            (
                "src/Other.hx",
                "var a = @:privateAccess floor.floor;\nvar b = @:privateAccess x.y;\n",
            ),
        ];
        assert_eq!(
            notes(&reach_of(&files), None),
            [
                "src/Main.hx:2: reads private members (@:privateAccess), which change without notice, the api's as the game's: src/Main.hx (1, a whole class), src/Other.hx (2)"
            ]
        );
    }

    #[test]
    fn says_what_a_version_names_that_the_last_one_did_not() {
        let previous = reach_of(&[(
            "src/Main.hx",
            "JSONRPCService.getFunction(\"GetAllGifts\", root);\nvar a = @:privateAccess x.y;\n",
        )]);
        let new = reach_of(&[(
            "src/Main.hx",
            "JSONRPCService.getFunction(\"GetAllGifts\", root);\nJSONRPCService.getFunction(\"AcceptGift\", root);\nSys.getEnv(\"HOME\");\nvar a = @:privateAccess x.y;\nvar b = @:privateAccess x.z;\n",
        )]);
        assert_eq!(
            notes(&new, Some(&previous)),
            [
                "src/Main.hx:1: sends the server requests of its own, beside those the game's methods send for it: AcceptGift, GetAllGifts (new in this version: AcceptGift)",
                "src/Main.hx:3: names the player's system: Sys.getEnv (new in this version)",
                "src/Main.hx:4: reads private members (@:privateAccess), which change without notice, the api's as the game's: src/Main.hx (2)",
            ]
        );
        assert_eq!(notes(&previous, Some(&previous)).len(), 2);
        assert!(
            notes(&previous, Some(&previous))
                .iter()
                .all(|note| !note.contains("new in this version"))
        );
    }
}
