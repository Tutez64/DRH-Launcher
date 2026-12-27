use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, HeaderMap, USER_AGENT};
use serde::Deserialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error_chain::with_sources;
use crate::http_client::client_builder;
use crate::paths;
use crate::platform::Platform;
use crate::preview;
use crate::release_manifest::{
    FIXED_MANIFEST_ASSET_NAME, ManifestLaunchOptions, ReleaseManifest, is_manifest_asset_name,
    validate_sha256, versioned_manifest_asset_name,
};
use crate::release_source::ReleaseSource;
use crate::steam_buildid::resolve_steam_buildid;

#[derive(Clone, Debug)]
pub struct PlatformRelease {
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub metadata_source: ReleaseMetadataSource,
    pub asset: ReleaseAsset,
    pub launch_options: Option<ManifestLaunchOptions>,
    pub steam_buildid: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseMetadataSource {
    Manifest,
    GitHubAssetFallback,
}

impl ReleaseMetadataSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::GitHubAssetFallback => "GitHub asset fallback",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReleaseAsset {
    pub platform_id: String,
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub digest: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RepositoryRelease {
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub body: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub assets: Vec<RepositoryAsset>,
}

#[derive(Clone, Debug)]
pub struct RepositoryAsset {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct PlatformReleaseHistoryEntry {
    pub release: RepositoryRelease,
    pub platform_release: Option<PlatformRelease>,
    pub manifest_available: bool,
    pub unsupported_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    assets: Vec<GitHubAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

/// The latest release, or with `previews` the newest version, preview or
/// release.
pub fn discover_latest_platform_release(
    source: &ReleaseSource,
    platform: Platform,
    previews: bool,
) -> Result<PlatformRelease, String> {
    discover_latest_platform_release_with_manifest(source, platform, previews, false)
}

pub fn discover_latest_platform_release_for_install(
    source: &ReleaseSource,
    platform: Platform,
    previews: bool,
) -> Result<PlatformRelease, String> {
    discover_latest_platform_release_with_manifest(source, platform, previews, true)
}

fn discover_latest_platform_release_with_manifest(
    source: &ReleaseSource,
    platform: Platform,
    previews: bool,
    include_manifest: bool,
) -> Result<PlatformRelease, String> {
    if previews {
        return newest_platform_release_from(
            &format!("{}?per_page=20", source.api_releases_url()),
            platform,
        );
    }
    latest_platform_release_from(
        &source.latest_release_asset_url(FIXED_MANIFEST_ASSET_NAME),
        &source.api_latest_release_url(),
        source,
        platform,
        include_manifest,
    )
}

/// The latest release, read from the manifest attached to it under its
/// fixed name at `manifest_url`: a download from github.com, which GitHub's
/// limit of API requests without an account (60 an hour for each address,
/// shared by everyone behind it) does not count. A release made before that
/// name is read from the API at `api_url`; `include_manifest` then also
/// downloads its manifest, for an install.
fn latest_platform_release_from(
    manifest_url: &str,
    api_url: &str,
    source: &ReleaseSource,
    platform: Platform,
    include_manifest: bool,
) -> Result<PlatformRelease, String> {
    let client = github_client()?;

    if let Some(manifest) = download_manifest(
        &client,
        manifest_url,
        "Could not check GitHub releases",
        "GitHub release check failed",
    )? {
        return platform_release_from_manifest(source, platform, &manifest);
    }

    let response = client
        .get(api_url)
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|error| format!("Could not check GitHub releases: {}", with_sources(&error)))?;
    let release: GitHubRelease = api_success(response)
        .map_err(|error| format!("GitHub release check failed: {error}"))?
        .json()
        .map_err(|error| {
            format!(
                "Could not parse GitHub release response: {}",
                with_sources(&error)
            )
        })?;

    let manifest = if include_manifest {
        fetch_manifest_if_available(&client, &release)?
    } else {
        None
    };
    select_platform_release(release, platform, manifest.as_ref())
}

/// The newest version, preview or release, among the first releases the
/// API lists at `api_url`: GitHub's `latest` leaves previews out, and has no
/// address of its own for them. One request to the API, which only the
/// players who turned previews on make. Its manifest is downloaded with it,
/// for an install.
fn newest_platform_release_from(
    api_url: &str,
    platform: Platform,
) -> Result<PlatformRelease, String> {
    let client = github_client()?;
    let response = client
        .get(api_url)
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|error| format!("Could not check GitHub releases: {}", with_sources(&error)))?;
    let releases: Vec<GitHubRelease> = api_success(response)
        .map_err(|error| format!("GitHub release check failed: {error}"))?
        .json()
        .map_err(|error| {
            format!(
                "Could not parse GitHub release response: {}",
                with_sources(&error)
            )
        })?;
    let release = releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| preview::rank(&release.tag_name).map(|rank| (rank, release)))
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, release)| release)
        .ok_or_else(|| "GitHub release check failed: no published release".to_string())?;

    let manifest = fetch_manifest_if_available(&client, &release)?;
    select_platform_release(release, platform, manifest.as_ref())
}

pub fn discover_platform_release_history(
    source: &ReleaseSource,
    platform: Platform,
) -> Result<Vec<PlatformReleaseHistoryEntry>, String> {
    let releases = fetch_repository_releases(source)?;
    Ok(releases
        .into_iter()
        .filter(|release| !release.draft)
        .map(|release| {
            let manifest_available = release_has_manifest(&release);
            let repository_release = repository_release_from_github(&release);
            match select_platform_release(release.clone(), platform, None) {
                Ok(platform_release) => PlatformReleaseHistoryEntry {
                    release: repository_release,
                    platform_release: Some(platform_release),
                    manifest_available,
                    unsupported_reason: None,
                },
                Err(error) => PlatformReleaseHistoryEntry {
                    release: repository_release,
                    platform_release: None,
                    manifest_available,
                    unsupported_reason: Some(error),
                },
            }
        })
        .collect())
}

pub fn discover_repository_release_history(
    source: &ReleaseSource,
) -> Result<Vec<RepositoryRelease>, String> {
    Ok(fetch_repository_releases(source)?
        .into_iter()
        .filter(|release| !release.draft)
        .map(|release| repository_release_from_github(&release))
        .collect())
}

pub fn discover_platform_release_by_tag_for_install(
    source: &ReleaseSource,
    platform: Platform,
    tag: &str,
) -> Result<PlatformRelease, String> {
    platform_release_by_tag_from(
        &source.release_asset_url(tag, &versioned_manifest_asset_name(tag)),
        &source.api_release_by_tag_url(tag),
        source,
        platform,
        tag,
    )
}

/// Release `tag`, read from its manifest at `manifest_url`, a download from
/// github.com, as the latest release is; one without is read from the API
/// at `api_url`.
fn platform_release_by_tag_from(
    manifest_url: &str,
    api_url: &str,
    source: &ReleaseSource,
    platform: Platform,
    tag: &str,
) -> Result<PlatformRelease, String> {
    let client = github_client()?;
    if let Some(manifest) = download_manifest(
        &client,
        manifest_url,
        &format!("Could not check GitHub release {tag}"),
        &format!("GitHub release {tag} check failed"),
    )? {
        if manifest.version.trim() != tag.trim() {
            return Err(format!(
                "Manifest version {} does not match GitHub release tag {tag}",
                manifest.version
            ));
        }
        return platform_release_from_manifest(source, platform, &manifest);
    }

    let release = fetch_api_release_by_tag(&client, api_url, tag)?;
    let manifest = fetch_manifest_if_available(&client, &release)?;
    select_platform_release(release, platform, manifest.as_ref())
}

fn fetch_api_release_by_tag(
    client: &Client,
    api_url: &str,
    tag: &str,
) -> Result<GitHubRelease, String> {
    let response = client
        .get(api_url)
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|error| {
            format!(
                "Could not check GitHub release {tag}: {}",
                with_sources(&error)
            )
        })?;
    api_success(response)
        .map_err(|error| format!("GitHub release {tag} check failed: {error}"))?
        .json()
        .map_err(|error| {
            format!(
                "Could not parse GitHub release {tag}: {}",
                with_sources(&error)
            )
        })
}

fn github_client() -> Result<Client, String> {
    client_builder(Duration::from_secs(15))
        .build()
        .map_err(|error| format!("Could not create GitHub client: {}", with_sources(&error)))
}

/// The manifest at `url`, or `None` when there is no such file. `unreachable`
/// and `failed` begin the messages of a request that does not get through
/// and of one GitHub refuses.
fn download_manifest(
    client: &Client,
    url: &str,
    unreachable: &str,
    failed: &str,
) -> Result<Option<ReleaseManifest>, String> {
    let response = client
        .get(url)
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/octet-stream")
        .send()
        .map_err(|error| format!("{unreachable}: {}", with_sources(&error)))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let contents = response
        .error_for_status()
        .map_err(|error| format!("{failed}: {}", with_sources(&error)))?
        .text()
        .map_err(|error| format!("Could not read release manifest: {}", with_sources(&error)))?;
    ReleaseManifest::parse(&contents).map(Some)
}

/// `response` when it succeeded, or why GitHub's API refused it: past its
/// limits, when to try again.
pub(crate) fn api_success(response: Response) -> Result<Response, String> {
    if let Some(message) =
        rate_limit_message(response.status(), response.headers(), SystemTime::now())
    {
        return Err(message);
    }
    response
        .error_for_status()
        .map_err(|error| with_sources(&error))
}

/// What a refusal for going past GitHub's API limits says to do, from the
/// headers GitHub sends with it; `None` for any other answer.
fn rate_limit_message(status: StatusCode, headers: &HeaderMap, now: SystemTime) -> Option<String> {
    if status != StatusCode::FORBIDDEN && status != StatusCode::TOO_MANY_REQUESTS {
        return None;
    }
    let number =
        |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };
    if let Some(seconds) = number("retry-after") {
        return Some(format!(
            "GitHub received too many requests from this network at once. Try again {}.",
            in_minutes(seconds)
        ));
    }
    if number("x-ratelimit-remaining") != Some(0) {
        return None;
    }
    let limit = number("x-ratelimit-limit").map_or(String::new(), |limit| format!("{limit} "));
    let now = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let when = number("x-ratelimit-reset").map_or("later".to_string(), |reset| {
        in_minutes(reset.saturating_sub(now))
    });
    Some(format!(
        "this network has used up the {limit}requests an hour GitHub allows without an account, shared by everyone on the same internet address. Try again {when}."
    ))
}

fn in_minutes(seconds: u64) -> String {
    match seconds.div_ceil(60) {
        0 | 1 => "in a minute".to_string(),
        minutes => format!("in {minutes} minutes"),
    }
}

fn fetch_repository_releases(source: &ReleaseSource) -> Result<Vec<GitHubRelease>, String> {
    let client = github_client()?;
    let response = client
        .get(format!("{}?per_page=100", source.api_releases_url()))
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|error| {
            format!(
                "Could not check GitHub release history: {}",
                with_sources(&error)
            )
        })?;
    api_success(response)
        .map_err(|error| format!("GitHub release history check failed: {error}"))?
        .json()
        .map_err(|error| {
            format!(
                "Could not parse GitHub release history: {}",
                with_sources(&error)
            )
        })
}

fn repository_release_from_github(release: &GitHubRelease) -> RepositoryRelease {
    RepositoryRelease {
        version: release.tag_name.clone(),
        name: release
            .name
            .clone()
            .unwrap_or_else(|| "Unnamed release".to_string()),
        html_url: release.html_url.clone(),
        body: release.body.clone().unwrap_or_default(),
        published_at: release.published_at.clone(),
        prerelease: release.prerelease,
        assets: release
            .assets
            .iter()
            .map(|asset| RepositoryAsset {
                name: asset.name.clone(),
                size: asset.size,
            })
            .collect(),
    }
}

fn release_has_manifest(release: &GitHubRelease) -> bool {
    release
        .assets
        .iter()
        .any(|asset| is_manifest_asset_name(&asset.name, &release.tag_name))
}

fn fetch_manifest_if_available(
    client: &Client,
    release: &GitHubRelease,
) -> Result<Option<ReleaseManifest>, String> {
    let Some(manifest_asset) = release
        .assets
        .iter()
        .find(|asset| is_manifest_asset_name(&asset.name, &release.tag_name))
    else {
        return Ok(None);
    };

    let contents = client
        .get(&manifest_asset.browser_download_url)
        .header(USER_AGENT, "DRH-Launcher")
        .header(ACCEPT, "application/octet-stream")
        .send()
        .map_err(|error| {
            format!(
                "Could not download release manifest: {}",
                with_sources(&error)
            )
        })?
        .error_for_status()
        .map_err(|error| format!("Release manifest download failed: {}", with_sources(&error)))?
        .text()
        .map_err(|error| format!("Could not read release manifest: {}", with_sources(&error)))?;

    ReleaseManifest::parse(&contents).map(Some)
}

/// Release `tag`'s manifest: downloaded from github.com, or through the API
/// for a release that holds it under another name, if any.
pub fn fetch_release_manifest(
    source: &ReleaseSource,
    tag: &str,
) -> Result<Option<ReleaseManifest>, String> {
    let client = github_client()?;
    if let Some(manifest) = download_manifest(
        &client,
        &source.release_asset_url(tag, &versioned_manifest_asset_name(tag)),
        &format!("Could not check GitHub release {tag}"),
        &format!("GitHub release {tag} check failed"),
    )? {
        return Ok(Some(manifest));
    }
    let release = fetch_api_release_by_tag(&client, &source.api_release_by_tag_url(tag), tag)?;
    fetch_manifest_if_available(&client, &release)
}

fn select_platform_release(
    release: GitHubRelease,
    platform: Platform,
    manifest: Option<&ReleaseManifest>,
) -> Result<PlatformRelease, String> {
    if let Some(manifest) = manifest {
        return select_manifest_platform(release, platform, manifest);
    }

    select_platform_asset_fallback(release, platform)
}

fn select_manifest_platform(
    release: GitHubRelease,
    platform: Platform,
    manifest: &ReleaseManifest,
) -> Result<PlatformRelease, String> {
    if manifest.version.trim() != release.tag_name.trim() {
        return Err(format!(
            "Manifest version {} does not match GitHub release tag {}",
            manifest.version, release.tag_name
        ));
    }
    let name = release
        .name
        .unwrap_or_else(|| "Unnamed release".to_string());
    manifest_platform_release(manifest, platform, name, release.html_url, |archive| {
        release
            .assets
            .iter()
            .find(|asset| asset.name == archive)
            .map(|asset| asset.browser_download_url.clone())
            .ok_or_else(|| {
                format!(
                    "Manifest {} references archive {archive}, but no matching GitHub asset was found",
                    manifest.version
                )
            })
    })
}

/// The release `manifest` describes, read without the API: its version is
/// its tag, and its page and archive are at the addresses GitHub gives every
/// release. Its name is the one DRH's release workflow gives it.
fn platform_release_from_manifest(
    source: &ReleaseSource,
    platform: Platform,
    manifest: &ReleaseManifest,
) -> Result<PlatformRelease, String> {
    let tag = paths::safe_file_name(manifest.version.trim(), "Manifest version")?;
    manifest_platform_release(
        manifest,
        platform,
        format!("Dungeon Rampage Haxe {tag}"),
        source.release_page_url(tag),
        |archive| Ok(source.release_asset_url(tag, archive)),
    )
}

/// `platform`'s archive in `manifest`, downloaded from the address
/// `download_url` gives for its name.
fn manifest_platform_release(
    manifest: &ReleaseManifest,
    platform: Platform,
    name: String,
    html_url: String,
    download_url: impl FnOnce(&str) -> Result<String, String>,
) -> Result<PlatformRelease, String> {
    let manifest_platform = manifest.platform(platform)?;
    validate_manifest_archive_name(&manifest_platform.archive)?;
    let sha256 = validate_sha256(
        &manifest_platform.sha256,
        &format!("Manifest {} SHA-256", manifest.version),
    )?;
    let download_url = download_url(&manifest_platform.archive)?;

    Ok(PlatformRelease {
        version: manifest.version.clone(),
        name,
        html_url,
        metadata_source: ReleaseMetadataSource::Manifest,
        launch_options: manifest.launch_options.clone(),
        steam_buildid: resolve_steam_buildid(&manifest.version, manifest.steam_buildid),
        asset: ReleaseAsset {
            platform_id: platform.id().to_string(),
            name: manifest_platform.archive.clone(),
            download_url,
            size: manifest_platform.size,
            digest: Some(format!("sha256:{sha256}")),
        },
    })
}

fn select_platform_asset_fallback(
    release: GitHubRelease,
    platform: Platform,
) -> Result<PlatformRelease, String> {
    let expected_asset_name = platform.release_asset_name(&release.tag_name);
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == expected_asset_name)
        .ok_or_else(|| {
            format!(
                "Release {} does not contain expected asset: {expected_asset_name}",
                release.tag_name
            )
        })?;

    let steam_buildid = resolve_steam_buildid(&release.tag_name, None);
    Ok(PlatformRelease {
        version: release.tag_name,
        name: release
            .name
            .unwrap_or_else(|| "Unnamed release".to_string()),
        html_url: release.html_url,
        metadata_source: ReleaseMetadataSource::GitHubAssetFallback,
        launch_options: None,
        steam_buildid,
        asset: ReleaseAsset {
            platform_id: platform.id().to_string(),
            name: asset.name,
            download_url: asset.browser_download_url,
            size: asset.size,
            digest: asset.digest,
        },
    })
}

fn validate_manifest_archive_name(name: &str) -> Result<(), String> {
    let name = paths::safe_file_name(name, "Manifest archive name")?;
    if name == "cache.txt" {
        return Err("Manifest archive name conflicts with the download cache index".to_string());
    }
    if name.ends_with(".download") {
        return Err("Manifest archive name conflicts with temporary downloads".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::test_server::serve_with;
    use reqwest::header::HeaderValue;

    const TEST_SHA256: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn linux_manifest(version: &str, archive: &str) -> Vec<u8> {
        format!(
            r#"{{
                "version": "{version}",
                "platforms": {{
                    "linux-x64": {{
                        "archive": "{archive}",
                        "sha256": "{TEST_SHA256}",
                        "size": 123
                    }}
                }}
            }}"#
        )
        .into_bytes()
    }

    #[test]
    fn reads_the_latest_release_from_its_fixed_name_manifest_without_the_api() {
        let server = serve_with(|_| {
            vec![(
                "/manifest.json".to_string(),
                linux_manifest("V21", "Dungeon.Rampage.Haxe.V21.Linux.tar.gz"),
            )]
        });

        // The API is not served: a request to it would fail the check.
        let release = latest_platform_release_from(
            &format!("{server}/manifest.json"),
            &format!("{server}/api/releases/latest"),
            &ReleaseSource::drh(),
            Platform::LinuxX64,
            false,
        )
        .unwrap();

        assert_eq!(release.version, "V21");
        assert_eq!(release.name, "Dungeon Rampage Haxe V21");
        assert_eq!(release.metadata_source, ReleaseMetadataSource::Manifest);
        assert_eq!(
            release.html_url,
            "https://github.com/Tutez64/Dungeon-Rampage-Haxe/releases/tag/V21"
        );
        assert_eq!(
            release.asset.download_url,
            "https://github.com/Tutez64/Dungeon-Rampage-Haxe/releases/download/V21/Dungeon.Rampage.Haxe.V21.Linux.tar.gz"
        );
        assert_eq!(release.asset.size, 123);
        assert_eq!(
            release.asset.digest.as_deref(),
            Some(format!("sha256:{TEST_SHA256}").as_str())
        );
    }

    #[test]
    fn reads_a_latest_release_without_the_fixed_name_manifest_from_the_api() {
        let server = serve_with(|address| {
            let release = format!(
                r#"{{
                    "tag_name": "V20",
                    "name": "Dungeon Rampage Haxe V20",
                    "html_url": "https://example.test/V20",
                    "assets": [
                        {{
                            "name": "Dungeon.Rampage.Haxe.V20.Linux.tar.gz",
                            "browser_download_url": "{address}/linux.tar.gz",
                            "size": 20,
                            "digest": "sha256:{TEST_SHA256}"
                        }},
                        {{
                            "name": "Dungeon.Rampage.Haxe.V20.manifest.json",
                            "browser_download_url": "{address}/versioned-manifest.json",
                            "size": 1
                        }}
                    ]
                }}"#
            );
            vec![
                ("/api/releases/latest".to_string(), release.into_bytes()),
                (
                    "/versioned-manifest.json".to_string(),
                    linux_manifest("V20", "Dungeon.Rampage.Haxe.V20.Linux.tar.gz"),
                ),
            ]
        });
        let latest = |include_manifest| {
            latest_platform_release_from(
                &format!("{server}/manifest.json"),
                &format!("{server}/api/releases/latest"),
                &ReleaseSource::drh(),
                Platform::LinuxX64,
                include_manifest,
            )
            .unwrap()
        };

        let checked = latest(false);
        assert_eq!(checked.version, "V20");
        assert_eq!(
            checked.metadata_source,
            ReleaseMetadataSource::GitHubAssetFallback
        );
        assert_eq!(checked.asset.download_url, format!("{server}/linux.tar.gz"));

        let for_install = latest(true);
        assert_eq!(for_install.metadata_source, ReleaseMetadataSource::Manifest);
        assert_eq!(for_install.asset.size, 123);
        assert_eq!(
            for_install.asset.download_url,
            format!("{server}/linux.tar.gz")
        );
    }

    #[test]
    fn rejects_a_tag_manifest_for_another_version() {
        let server = serve_with(|_| {
            vec![(
                "/manifest.json".to_string(),
                linux_manifest("V19", "Dungeon.Rampage.Haxe.V19.Linux.tar.gz"),
            )]
        });

        let error = platform_release_by_tag_from(
            &format!("{server}/manifest.json"),
            &format!("{server}/api/releases/tags/V20"),
            &ReleaseSource::drh(),
            Platform::LinuxX64,
            "V20",
        )
        .unwrap_err();

        assert!(error.contains("does not match GitHub release tag V20"));
    }

    #[test]
    fn rejects_a_manifest_version_that_is_not_a_tag() {
        let manifest = ReleaseManifest::parse(&String::from_utf8_lossy(&linux_manifest(
            "../V21",
            "Dungeon.Rampage.Haxe.V21.Linux.tar.gz",
        )))
        .unwrap();

        let error =
            platform_release_from_manifest(&ReleaseSource::drh(), Platform::LinuxX64, &manifest)
                .unwrap_err();

        assert!(error.contains("not a file name"));
    }

    /// A release of the API's list, with its Linux archive and manifest
    /// served at `address`.
    fn listed_release(address: &str, tag: &str, prerelease: bool, draft: bool) -> String {
        format!(
            r#"{{
                "tag_name": "{tag}",
                "name": "Dungeon Rampage Haxe {tag}",
                "html_url": "https://example.test/{tag}",
                "prerelease": {prerelease},
                "draft": {draft},
                "assets": [
                    {{
                        "name": "Dungeon.Rampage.Haxe.{tag}.Linux.tar.gz",
                        "browser_download_url": "{address}/{tag}.tar.gz",
                        "size": 20
                    }},
                    {{
                        "name": "Dungeon.Rampage.Haxe.{tag}.manifest.json",
                        "browser_download_url": "{address}/{tag}.manifest.json",
                        "size": 1
                    }}
                ]
            }}"#
        )
    }

    fn newest_of(tags: &[(&str, bool, bool)]) -> Result<PlatformRelease, String> {
        let server = serve_with(|address| {
            let listed: Vec<String> = tags
                .iter()
                .map(|(tag, prerelease, draft)| listed_release(address, tag, *prerelease, *draft))
                .collect();
            let mut files = vec![(
                "/api/releases".to_string(),
                format!("[{}]", listed.join(",")).into_bytes(),
            )];
            for (tag, _, _) in tags {
                files.push((
                    format!("/{tag}.manifest.json"),
                    linux_manifest(tag, &format!("Dungeon.Rampage.Haxe.{tag}.Linux.tar.gz")),
                ));
            }
            files
        });
        newest_platform_release_from(&format!("{server}/api/releases"), Platform::LinuxX64)
    }

    #[test]
    fn offers_the_newest_preview_with_previews_on() {
        // As GitHub lists them: a preview made from the same commit as a
        // release may come after it.
        let newest = newest_of(&[
            ("V20", false, false),
            ("V21-preview.2", true, false),
            ("V21-preview.3", true, true),
            ("V21-preview.1", true, false),
        ])
        .unwrap();

        assert_eq!(newest.version, "V21-preview.2");
        assert_eq!(newest.metadata_source, ReleaseMetadataSource::Manifest);
        assert_eq!(newest.asset.size, 123);
    }

    #[test]
    fn offers_a_release_over_its_previews() {
        let newest = newest_of(&[
            ("V21-preview.3", true, false),
            ("V21", false, false),
            ("V21-preview.2", true, false),
        ])
        .unwrap();

        assert_eq!(newest.version, "V21");
    }

    #[test]
    fn says_when_github_lists_no_release() {
        let error = newest_of(&[("V21-preview.1", true, true)]).unwrap_err();

        assert!(error.contains("no published release"));
    }

    fn rate_limit_headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn says_when_the_hourly_requests_come_back() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let headers = rate_limit_headers(&[
            ("x-ratelimit-limit", "60"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1001380"),
        ]);

        let message = rate_limit_message(StatusCode::FORBIDDEN, &headers, now).unwrap();

        assert_eq!(
            message,
            "this network has used up the 60 requests an hour GitHub allows without an account, shared by everyone on the same internet address. Try again in 23 minutes."
        );
    }

    #[test]
    fn says_to_wait_a_minute_for_a_reset_already_past() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let headers = rate_limit_headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "999990"),
        ]);

        let message = rate_limit_message(StatusCode::TOO_MANY_REQUESTS, &headers, now).unwrap();

        assert!(message.contains("used up the requests an hour"));
        assert!(message.ends_with("Try again in a minute."));
    }

    #[test]
    fn says_to_wait_for_too_many_requests_at_once() {
        let headers = rate_limit_headers(&[("retry-after", "150")]);

        let message =
            rate_limit_message(StatusCode::FORBIDDEN, &headers, SystemTime::now()).unwrap();

        assert_eq!(
            message,
            "GitHub received too many requests from this network at once. Try again in 3 minutes."
        );
    }

    #[test]
    fn leaves_other_refusals_to_their_status() {
        let remaining = rate_limit_headers(&[("x-ratelimit-remaining", "12")]);
        let exhausted = rate_limit_headers(&[("x-ratelimit-remaining", "0")]);

        assert!(rate_limit_message(StatusCode::FORBIDDEN, &remaining, SystemTime::now()).is_none());
        assert!(rate_limit_message(StatusCode::NOT_FOUND, &exhausted, SystemTime::now()).is_none());
        assert!(
            rate_limit_message(StatusCode::FORBIDDEN, &HeaderMap::new(), SystemTime::now())
                .is_none()
        );
    }

    #[test]
    fn selects_asset_matching_platform_naming_rule() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![
                GitHubAsset {
                    name: "Dungeon.Rampage.Haxe.V4.Windows.zip".to_string(),
                    browser_download_url: "https://example.test/windows.zip".to_string(),
                    size: 10,
                    digest: Some("sha256:windows".to_string()),
                },
                GitHubAsset {
                    name: "Dungeon.Rampage.Haxe.V4.Linux.tar.gz".to_string(),
                    browser_download_url: "https://example.test/linux.tar.gz".to_string(),
                    size: 20,
                    digest: Some("sha256:linux".to_string()),
                },
            ],
        };

        let selected = select_platform_release(release, Platform::LinuxX64, None).unwrap();

        assert_eq!(selected.version, "V4");
        assert_eq!(
            selected.metadata_source,
            ReleaseMetadataSource::GitHubAssetFallback
        );
        assert_eq!(selected.asset.name, "Dungeon.Rampage.Haxe.V4.Linux.tar.gz");
        assert_eq!(selected.asset.size, 20);
        assert_eq!(selected.asset.digest.as_deref(), Some("sha256:linux"));
        assert!(selected.launch_options.is_none());
        assert!(selected.steam_buildid.is_none());
    }

    #[test]
    fn reports_missing_platform_asset() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: None,
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: Vec::new(),
        };

        let error = select_platform_release(release, Platform::WindowsX64, None).unwrap_err();

        assert!(error.contains("Dungeon.Rampage.Haxe.V4.Windows.zip"));
    }

    #[test]
    fn selects_platform_from_manifest_when_available() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "custom-linux.tar.gz".to_string(),
                browser_download_url: "https://example.test/custom-linux.tar.gz".to_string(),
                size: 999,
                digest: Some("sha256:ignored".to_string()),
            }],
        };
        let manifest = ReleaseManifest::parse(&format!(
            r#"{{
                "version": "V4",
                "steam_buildid": 23435799,
                "platforms": {{
                    "linux-x64": {{
                        "archive": "custom-linux.tar.gz",
                        "sha256": "{TEST_SHA256}",
                        "size": 123
                    }}
                }},
                "launch_options": {{
                    "game_arguments": [
                        {{
                            "name": "want-zoom",
                            "flag": "--want-zoom",
                            "default": false,
                            "recommended": true
                        }}
                    ]
                }}
            }}"#,
        ))
        .unwrap();

        let selected =
            select_platform_release(release, Platform::LinuxX64, Some(&manifest)).unwrap();

        assert_eq!(selected.version, "V4");
        assert_eq!(selected.metadata_source, ReleaseMetadataSource::Manifest);
        assert_eq!(selected.asset.name, "custom-linux.tar.gz");
        assert_eq!(
            selected.asset.download_url,
            "https://example.test/custom-linux.tar.gz"
        );
        assert_eq!(selected.asset.size, 123);
        assert_eq!(
            selected.asset.digest.as_deref(),
            Some(format!("sha256:{TEST_SHA256}").as_str())
        );
        assert_eq!(
            selected.launch_options.unwrap().game_arguments[0].recommended,
            Some(true)
        );
        assert_eq!(selected.steam_buildid, Some(23435799));
    }

    #[test]
    fn fills_steam_buildid_from_catalog_when_manifest_omits_it() {
        let release = GitHubRelease {
            tag_name: "V13".to_string(),
            name: Some("Dungeon Rampage Haxe V13".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "Dungeon.Rampage.Haxe.V13.Linux.tar.gz".to_string(),
                browser_download_url: "https://example.test/linux.tar.gz".to_string(),
                size: 20,
                digest: Some("sha256:linux".to_string()),
            }],
        };

        let selected = select_platform_release(release, Platform::LinuxX64, None).unwrap();

        assert_eq!(selected.steam_buildid, Some(25038329));
    }

    #[test]
    fn rejects_manifest_archive_paths() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "../evil.tar.gz".to_string(),
                browser_download_url: "https://example.test/evil.tar.gz".to_string(),
                size: 999,
                digest: Some("sha256:ignored".to_string()),
            }],
        };
        let manifest = ReleaseManifest::parse(&format!(
            r#"{{
                "version": "V4",
                "platforms": {{
                    "linux-x64": {{
                        "archive": "../evil.tar.gz",
                        "sha256": "{TEST_SHA256}",
                        "size": 123
                    }}
                }}
            }}"#,
        ))
        .unwrap();

        let error =
            select_platform_release(release, Platform::LinuxX64, Some(&manifest)).unwrap_err();

        assert!(error.contains("not a file name"));
    }

    #[test]
    fn rejects_manifest_archive_reserved_names() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "cache.txt".to_string(),
                browser_download_url: "https://example.test/cache.txt".to_string(),
                size: 999,
                digest: Some("sha256:ignored".to_string()),
            }],
        };
        let manifest = ReleaseManifest::parse(&format!(
            r#"{{
                "version": "V4",
                "platforms": {{
                    "linux-x64": {{
                        "archive": "cache.txt",
                        "sha256": "{TEST_SHA256}",
                        "size": 123
                    }}
                }}
            }}"#,
        ))
        .unwrap();

        let error =
            select_platform_release(release, Platform::LinuxX64, Some(&manifest)).unwrap_err();

        assert!(error.contains("download cache index"));
    }

    #[test]
    fn rejects_manifest_version_that_does_not_match_tag() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "custom-linux.tar.gz".to_string(),
                browser_download_url: "https://example.test/custom-linux.tar.gz".to_string(),
                size: 999,
                digest: None,
            }],
        };
        let manifest = ReleaseManifest::parse(&format!(
            r#"{{
                "version": "V5",
                "platforms": {{
                    "linux-x64": {{
                        "archive": "custom-linux.tar.gz",
                        "sha256": "{TEST_SHA256}",
                        "size": 123
                    }}
                }}
            }}"#
        ))
        .unwrap();

        let error =
            select_platform_release(release, Platform::LinuxX64, Some(&manifest)).unwrap_err();

        assert!(error.contains("does not match GitHub release tag"));
    }

    #[test]
    fn rejects_manifest_with_invalid_sha256() {
        let release = GitHubRelease {
            tag_name: "V4".to_string(),
            name: Some("Dungeon Rampage Haxe V4".to_string()),
            html_url: "https://example.test/release".to_string(),
            body: None,
            published_at: None,
            prerelease: false,
            draft: false,
            assets: vec![GitHubAsset {
                name: "custom-linux.tar.gz".to_string(),
                browser_download_url: "https://example.test/custom-linux.tar.gz".to_string(),
                size: 999,
                digest: None,
            }],
        };
        let manifest = ReleaseManifest::parse(
            r#"{
                "version": "V4",
                "platforms": {
                    "linux-x64": {
                        "archive": "custom-linux.tar.gz",
                        "sha256": "short",
                        "size": 123
                    }
                }
            }"#,
        )
        .unwrap();

        let error =
            select_platform_release(release, Platform::LinuxX64, Some(&manifest)).unwrap_err();

        assert!(error.contains("64-character SHA-256"));
    }

    #[test]
    fn builds_repository_release_history_entry() {
        let release = GitHubRelease {
            tag_name: "v0.2.0".to_string(),
            name: None,
            html_url: "https://example.test/release".to_string(),
            body: Some("Changelog".to_string()),
            published_at: Some("2026-06-17T12:00:00Z".to_string()),
            prerelease: true,
            draft: false,
            assets: Vec::new(),
        };

        let entry = repository_release_from_github(&release);

        assert_eq!(entry.version, "v0.2.0");
        assert_eq!(entry.name, "Unnamed release");
        assert_eq!(entry.body, "Changelog");
        assert_eq!(entry.published_at.as_deref(), Some("2026-06-17T12:00:00Z"));
        assert!(entry.prerelease);
        assert!(entry.assets.is_empty());
    }
}
