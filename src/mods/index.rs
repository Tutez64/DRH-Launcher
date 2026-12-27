//! The mod index: one entry per mod version, read from a static file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{ETAG, IF_NONE_MATCH, USER_AGENT};
use serde::{Deserialize, Serialize};

use super::manifest::{MAX_AUTHOR_CHARS, MAX_DESCRIPTION_CHARS, MAX_NAME_CHARS, shortened};
use super::version::Version;

use crate::error_chain::with_sources;
use crate::http_client::client_builder;

const DEFAULT_INDEX_URL: &str = "https://tutez64.github.io/DRH-Mods-Index/index.json";

/// The generated file's format this launcher reads.
pub const FORMAT: u64 = 1;

/// `DRHL_MOD_INDEX_URL` at run time, then at compile time, then the
/// official index: test builds point at another one, as with
/// `DRHL_UPDATE_ENDPOINT`.
pub fn index_url() -> String {
    let runtime = std::env::var("DRHL_MOD_INDEX_URL").ok();
    [runtime.as_deref(), option_env!("DRHL_MOD_INDEX_URL")]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|url| !url.is_empty())
        .unwrap_or(DEFAULT_INDEX_URL)
        .to_string()
}

/// One version of a mod, as `--pack-mod` writes it and the index lists it.
/// Field order is the game document's.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    #[serde(default)]
    pub long_description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drh: Option<String>,
    #[serde(default)]
    pub uses: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<String, String>,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yanked: Option<String>,
    /// When this version's release was published, as GitHub writes it
    /// (`2026-11-16T23:26:40Z`). `--build-index` adds it: an entry file has
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    /// How many times this version's zip had been downloaded when the index
    /// was generated. Added as `published` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
}

impl Entry {
    pub fn parsed_version(&self) -> Option<Version> {
        Version::parse(&self.version)
    }

    /// As an index file: two-space JSON and a final newline.
    pub fn to_file_text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("an entry serializes");
        text.push('\n');
        text
    }
}

#[derive(Debug, Deserialize)]
struct IndexFile {
    #[serde(default)]
    entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub struct Index {
    pub entries: Vec<Entry>,
}

impl Index {
    pub fn parse(text: &str) -> Result<Self, String> {
        let format = serde_json::from_str::<serde_json::Value>(text)
            .map_err(|error| format!("The mod index is not valid JSON: {error}"))?
            .get("format")
            .and_then(serde_json::Value::as_u64);
        if format != Some(FORMAT) {
            return Err(
                "The mod index has a format this launcher does not know: update DRH Launcher."
                    .to_string(),
            );
        }
        let mut file: IndexFile = serde_json::from_str(text)
            .map_err(|error| format!("Could not read the mod index: {error}"))?;
        // The index CI holds entries to these; a hand-made index may not.
        for entry in &mut file.entries {
            entry.name = shortened(&entry.name, MAX_NAME_CHARS);
            entry.author = shortened(&entry.author, MAX_AUTHOR_CHARS);
            entry.description = shortened(&entry.description, MAX_DESCRIPTION_CHARS);
        }
        Ok(Self {
            entries: file.entries,
        })
    }

    pub fn fetch() -> Result<Self, String> {
        Self::parse(&fetch_text()?)
    }

    /// Fetches the index and keeps a copy in `cache`, for when it cannot be
    /// fetched. With a copy, it only asks whether the index changed since,
    /// by the `ETag` it came with: unchanged, the answer is a few hundred
    /// bytes rather than the whole index, and the copy is the index. The
    /// launcher asks every hour, and the index changes about once a day.
    pub fn fetch_and_cache(cache: &Path) -> Result<Self, String> {
        fetch_and_cache_from(&index_url(), cache)
    }

    /// The copy `fetch_and_cache` kept, if it still reads.
    pub fn cached(cache: &Path) -> Option<Self> {
        Self::parse(&fs::read_to_string(cache).ok()?).ok()
    }

    /// Versions of `id` that are not yanked, highest first.
    pub fn versions(&self, id: &str) -> Vec<&Entry> {
        let mut versions: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|entry| entry.id == id && entry.yanked.is_none())
            .filter(|entry| entry.parsed_version().is_some())
            .collect();
        versions.sort_by_key(|entry| std::cmp::Reverse(entry.parsed_version()));
        versions
    }
}

fn fetch_and_cache_from(url: &str, cache: &Path) -> Result<Index, String> {
    let etag_file = etag_file(cache);
    let cached = Index::cached(cache);
    let etag = cached
        .as_ref()
        .and_then(|_| fs::read_to_string(&etag_file).ok())
        .map(|etag| etag.trim().to_string())
        .filter(|etag| !etag.is_empty());
    let failed = |error: reqwest::Error| {
        format!(
            "Could not fetch the mod index {url}: {}",
            with_sources(&error)
        )
    };
    let mut request = http_client()?.get(url).header(USER_AGENT, "DRH-Launcher");
    if let Some(etag) = &etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let response = request.send().map_err(failed)?;
    if response.status() == StatusCode::NOT_MODIFIED
        && let Some(index) = cached
    {
        return Ok(index);
    }
    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|etag| etag.to_str().ok())
        .map(str::to_string);
    let text = response
        .error_for_status()
        .and_then(|response| response.text())
        .map_err(failed)?;
    let index = Index::parse(&text)?;
    // Whole or not at all: the page and the sidebar's badge may both fetch
    // the index at once. The tag only with the copy it is for: a copy left
    // as it was must not pass for the index the tag names.
    match (crate::atomic_file::write(cache, text.as_bytes()), etag) {
        (Ok(()), Some(etag)) => {
            let _ = fs::write(&etag_file, etag);
        }
        _ => {
            let _ = fs::remove_file(&etag_file);
        }
    }
    Ok(index)
}

/// Beside the copy of the index: the `ETag` it came with.
fn etag_file(cache: &Path) -> PathBuf {
    let mut name = cache.as_os_str().to_owned();
    name.push(".etag");
    PathBuf::from(name)
}

fn fetch_text() -> Result<String, String> {
    let url = index_url();
    http_client()?
        .get(&url)
        .header(USER_AGENT, "DRH-Launcher")
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.text())
        .map_err(|error| {
            format!(
                "Could not fetch the mod index {url}: {}",
                with_sources(&error)
            )
        })
}

pub fn http_client() -> Result<Client, String> {
    client_builder(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("Could not create HTTP client: {}", with_sources(&error)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, version: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "version": version, "author": "me",
            "description": "d", "api": "1.0", "uses": [],
            "url": "https://github.com/me/m/releases/download/v1/m.zip",
            "size": 1, "sha256": "00", "source": "https://github.com/me/m"
        })
    }

    #[test]
    fn asks_only_whether_the_index_changed_once_it_has_a_copy() {
        use crate::mods::test_server::serve_answers;
        use std::sync::{Arc, Mutex};

        let index = |version: &str| {
            serde_json::json!({"format": 1, "entries": [entry("m", version)]}).to_string()
        };
        // The index the server holds, and its tag.
        let held = Arc::new(Mutex::new((index("1.0.0"), "\"one\"".to_string())));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let url = {
            let (held, asked) = (Arc::clone(&held), Arc::clone(&asked));
            serve_answers(move |request| {
                let (body, etag) = held.lock().unwrap().clone();
                let sent = request
                    .lines()
                    .find_map(|line| line.strip_prefix("if-none-match: "))
                    .map(str::to_string);
                asked.lock().unwrap().push(sent.clone());
                if sent.as_deref() == Some(etag.as_str()) {
                    return b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n".to_vec();
                }
                format!(
                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            })
        };
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("mod-index.json");
        let version = |index: Index| index.entries[0].version.clone();

        assert_eq!(
            version(fetch_and_cache_from(&url, &cache).unwrap()),
            "1.0.0"
        );
        assert_eq!(
            version(fetch_and_cache_from(&url, &cache).unwrap()),
            "1.0.0"
        );
        *held.lock().unwrap() = (index("1.1.0"), "\"two\"".to_string());
        assert_eq!(
            version(fetch_and_cache_from(&url, &cache).unwrap()),
            "1.1.0"
        );
        assert_eq!(version(Index::cached(&cache).unwrap()), "1.1.0");

        let one = Some("\"one\"".to_string());
        assert_eq!(*asked.lock().unwrap(), [None, one.clone(), one]);
    }

    #[test]
    fn asks_for_the_whole_index_when_its_copy_is_gone() {
        use crate::mods::test_server::serve_answers;

        let url = serve_answers(|request| {
            assert!(!request.contains("if-none-match"));
            let body = r#"{"format":1,"entries":[]}"#;
            format!(
                "HTTP/1.1 200 OK\r\nETag: \"t\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_bytes()
        });
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("mod-index.json");
        fs::write(etag_file(&cache), "\"t\"").unwrap();

        assert!(
            fetch_and_cache_from(&url, &cache)
                .unwrap()
                .entries
                .is_empty()
        );
    }

    #[test]
    fn refuses_an_unknown_format() {
        let error = Index::parse(r#"{"format":2,"entries":[]}"#).unwrap_err();
        assert!(error.contains("update DRH Launcher"));
    }

    #[test]
    fn lists_versions_highest_first_without_yanked_ones() {
        let mut yanked = entry("lib", "1.2.0");
        yanked["yanked"] = "broken".into();
        let text = serde_json::json!({
            "format": 1, "generated": "2026-10-10T12:00:00Z",
            "entries": [entry("lib", "1.10.0"), entry("lib", "1.9.0"), yanked, entry("other", "2.0.0")]
        })
        .to_string();
        let index = Index::parse(&text).unwrap();
        let versions: Vec<&str> = index
            .versions("lib")
            .iter()
            .map(|entry| entry.version.as_str())
            .collect();
        assert_eq!(versions, ["1.10.0", "1.9.0"]);
    }

    #[test]
    fn writes_fields_in_the_documented_order() {
        let entry: Entry = serde_json::from_value(entry("lib", "1.0.0")).unwrap();
        let text = entry.to_file_text();
        let keys: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix('"')?.split('"').next())
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "name",
                "version",
                "author",
                "description",
                "longDescription",
                "api",
                "uses",
                "url",
                "size",
                "sha256",
                "source"
            ]
        );
    }
}
