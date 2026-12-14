//! `--submit-mod`: the index entry of a published release, checked as the
//! index CI will, on a branch of the author's fork of the index, ready for a
//! pull request.

use std::fs;
use std::path::Path;
use std::process::Command;

use reqwest::StatusCode;
use reqwest::header::USER_AGENT;

use super::index::{Entry, http_client};
use super::index_ci::{
    EntryReport, Takeover, check_against_index, check_drh_online, read_index_dir,
};
use super::manifest::Manifest;
use super::release_zip::check_zip;
use super::repository::{self, git};

use crate::error_chain::with_sources;

const INDEX_REPOSITORY: &str = "Tutez64/DRH-Mods-Index";

/// `fork_owner` is the account holding the fork, the source's owner unless
/// given. With `gh`, the author opens the pull request with GitHub's CLI:
/// no page opens in the browser, and the command and what the page would
/// have shown are printed.
pub fn submit_mod(dir: &Path, fork_owner: Option<&str>, gh: bool) -> Result<(), String> {
    let manifest_text = fs::read_to_string(dir.join("mod.json"))
        .map_err(|error| format!("{}: no readable mod.json: {error}", dir.display()))?;
    let manifest = Manifest::parse(&manifest_text).map_err(|problems| problems.join("\n"))?;
    let version = manifest.version.to_string();
    let source = repository::source_of(dir)?;
    let owner = match fork_owner {
        Some(owner) => owner.to_string(),
        None => repository::owner(&source)
            .ok_or_else(|| format!("{source} has no owner"))?
            .to_string(),
    };

    let entry_url = format!(
        "{source}/releases/download/v{version}/{}-{version}.json",
        manifest.id
    );
    let entry = fetch_entry(&entry_url)?;
    if entry.id != manifest.id || entry.version != version || entry.source != source {
        return Err(format!(
            "{entry_url} is the entry of {} {} from {}, not of this mod.json ({} {version}) from {source}",
            entry.id, entry.version, entry.source, manifest.id
        ));
    }

    let work = std::env::temp_dir().join(format!("drhl-submit-{}-{version}", manifest.id));
    if work.exists() {
        fs::remove_dir_all(&work)
            .map_err(|error| format!("Could not clear {}: {error}", work.display()))?;
    }
    let upstream = format!("https://github.com/{INDEX_REPOSITORY}");
    let fork = format!("https://github.com/{owner}/DRH-Mods-Index");
    let result = clone_index(&work, &upstream).and_then(|base| {
        check_release(&entry, &work)?;
        if !page_exists(&fork)? {
            let fork_page = format!("https://github.com/{INDEX_REPOSITORY}/fork");
            let opened = !gh && crate::open_url(&fork_page).is_ok();
            return Err(format!(
                "No fork of the index at {fork}: fork it ({fork_page}{}), then run this again.",
                if opened {
                    ", opened in your browser"
                } else {
                    ""
                }
            ));
        }
        let template = pull_request_template(&work);
        commit_and_push(&work, &base, &entry, &fork).map(|pushed| (pushed, template))
    });
    let _ = fs::remove_dir_all(&work);
    let (pushed, template) = result?;
    let Pushed { base, branch, .. } = &pushed;

    let compare = format!(
        "https://github.com/{INDEX_REPOSITORY}/compare/{base}...{owner}:DRH-Mods-Index:{branch}?expand=1"
    );
    if pushed.replaced {
        println!(
            "Replaced {branch} on {fork}: an open pull request from it now shows {} {}. If a review asked for changes, click Re-request review on that pull request, for the reviewer to know it is ready again. If it is closed or was never opened, open one: {compare}",
            entry.id, entry.version
        );
    } else {
        println!("Pushed {branch} to {fork}. Open the pull request: {compare}");
    }
    if gh {
        println!(
            "Or, with GitHub's CLI: {}",
            gh_pr_create(&pushed, &owner, &entry)
        );
        if !template.is_empty() {
            println!("{template}");
        }
    } else if let Err(error) = crate::open_url(&compare) {
        println!("warning: could not open the browser: {error}");
    }
    Ok(())
}

/// The index's pull request template, on one line. It tells the author what
/// opening the pull request agrees to: the compare page shows it, `gh pr
/// create` does not, so `--gh` prints it.
fn pull_request_template(index: &Path) -> String {
    fs::read_to_string(index.join(".github").join("pull_request_template.md"))
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The release, checked as the index CI will check it against the index
/// cloned in `index`: its notes are printed, a problem stops the submission.
fn check_release(entry: &Entry, index: &Path) -> Result<(), String> {
    let indexed = read_index_dir(index)?;
    let mut report = EntryReport::default();
    check_against_index(entry, &indexed, Takeover::ToReview, &mut report);
    check_drh_online(entry, &mut report);
    let folder =
        std::env::temp_dir().join(format!("drhl-submit-{}-{}-zip", entry.id, entry.version));
    check_zip(entry, &folder, &indexed, None, &mut report);
    let _ = fs::remove_dir_all(&folder);
    for note in &report.notes {
        println!("note: {note}");
    }
    if report.problems.is_empty() {
        return Ok(());
    }
    for problem in &report.problems {
        println!("error: {problem}");
    }
    Err(format!(
        "{} problem(s) in the release v{}: the index would refuse it. Fix them, redo the release, then run this again.",
        report.problems.len(),
        entry.version
    ))
}

/// Clones the index into `work`; its default branch.
fn clone_index(work: &Path, upstream: &str) -> Result<String, String> {
    let work_text = work.to_string_lossy().into_owned();
    git(None, &["clone", "--quiet", upstream, &work_text])?;
    git(Some(work), &["symbolic-ref", "--short", "HEAD"])
}

/// What `commit_and_push` pushed.
#[derive(Debug, PartialEq, Eq)]
struct Pushed {
    /// The index's default branch.
    base: String,
    branch: String,
    /// The commit's title, for the pull request's.
    title: String,
    /// A branch of that name was replaced, such as the one of a pull request
    /// for a new version or a release redone before its merge.
    replaced: bool,
}

/// Adds the entry on a new branch of the index cloned in `work`, named after
/// the mod, and pushes it to the fork.
fn commit_and_push(work: &Path, base: &str, entry: &Entry, fork: &str) -> Result<Pushed, String> {
    let file = format!("mods/{}/{}.json", entry.id, entry.version);
    let path = work.join(&file);
    if path.exists() {
        return Err(format!(
            "{} {} is already in the index",
            entry.id, entry.version
        ));
    }
    // One branch a mod: its open pull request gets each version until merged,
    // and holds only the last, the branch being made again from the index.
    let branch = entry.id.clone();
    // A title without the version: GitHub keeps the first one.
    let title = if work.join("mods").join(&entry.id).is_dir() {
        format!("Update {}", entry.id)
    } else {
        format!("Add {}", entry.id)
    };
    git(Some(work), &["checkout", "--quiet", "-b", &branch])?;
    fs::create_dir_all(path.parent().expect("an entry path has a folder"))
        .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
    fs::write(&path, entry.to_file_text())
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    git(Some(work), &["add", &file])?;
    git(
        Some(work),
        &[
            "commit",
            "--quiet",
            "-m",
            &title,
            "-m",
            &format!("{} {}", entry.id, entry.version),
        ],
    )?;

    // Only over the branch as it was read here, never over a push made since.
    let existing = git(
        Some(work),
        &["ls-remote", fork, &format!("refs/heads/{branch}")],
    )?;
    let lease = format!(
        "--force-with-lease=refs/heads/{branch}:{}",
        existing.split_whitespace().next().unwrap_or("")
    );

    // Inherits the console: git may ask for the account's credentials.
    let pushed = Command::new("git")
        .arg("-C")
        .arg(work)
        .args([
            "push",
            "--quiet",
            &lease,
            fork,
            &format!("HEAD:refs/heads/{branch}"),
        ])
        .status()
        .map_err(|error| format!("Could not run git: {error}"))?;
    if !pushed.success() {
        return Err(format!("Could not push {branch} to {fork}"));
    }
    Ok(Pushed {
        base: base.to_string(),
        branch,
        title,
        replaced: !existing.is_empty(),
    })
}

/// The `gh` command that opens the pull request of `pushed`, for an author
/// or an agent with GitHub's CLI to skip the browser. A mod's id, a version
/// and a branch hold no character a shell would read in double quotes.
fn gh_pr_create(pushed: &Pushed, owner: &str, entry: &Entry) -> String {
    format!(
        "gh pr create --repo {INDEX_REPOSITORY} --base {} --head {owner}:{} --title \"{}\" --body \"{} {}\"",
        pushed.base, pushed.branch, pushed.title, entry.id, entry.version
    )
}

fn fetch_entry(url: &str) -> Result<Entry, String> {
    let response = http_client()?
        .get(url)
        .header(USER_AGENT, "DRH-Launcher")
        .send()
        .map_err(|error| format!("Could not fetch {url}: {}", with_sources(&error)))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(format!(
            "{url} is not there: publish the release (not a draft) that the release workflow built"
        ));
    }
    let text = response
        .error_for_status()
        .and_then(|response| response.text())
        .map_err(|error| format!("Could not fetch {url}: {}", with_sources(&error)))?;
    serde_json::from_str(&text).map_err(|error| format!("{url} is not an index entry: {error}"))
}

fn page_exists(url: &str) -> Result<bool, String> {
    let response = http_client()?
        .get(url)
        .header(USER_AGENT, "DRH-Launcher")
        .send()
        .map_err(|error| format!("Could not reach {url}: {}", with_sources(&error)))?;
    match response.status() {
        status if status.is_success() => Ok(true),
        StatusCode::NOT_FOUND => Ok(false),
        status => Err(format!("{url} answered {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        serde_json::from_value(serde_json::json!({
            "id": "cool_hud", "name": "Cool HUD", "version": "0.2.0", "author": "me",
            "description": "d", "api": "1.0", "uses": [],
            "url": "https://github.com/me/m/releases/download/v0.2.0/cool_hud-0.2.0.zip",
            "size": 1, "sha256": "00", "source": "https://github.com/me/m"
        }))
        .unwrap()
    }

    #[test]
    fn pushes_the_entry_on_a_branch_of_the_fork() {
        let root = tempfile::tempdir().unwrap();
        let seed = root.path().join("seed");
        let upstream = root.path().join("upstream.git");
        let fork = root.path().join("fork.git");
        let text = |path: &Path| path.to_string_lossy().into_owned();
        git(None, &["init", "--quiet", "-b", "master", &text(&seed)]).unwrap();
        fs::write(seed.join("README.md"), "index").unwrap();
        git(Some(&seed), &["add", "README.md"]).unwrap();
        git(
            Some(&seed),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "seed",
            ],
        )
        .unwrap();
        git(
            None,
            &["clone", "--quiet", "--bare", &text(&seed), &text(&upstream)],
        )
        .unwrap();
        git(
            None,
            &["clone", "--quiet", "--bare", &text(&upstream), &text(&fork)],
        )
        .unwrap();

        let work = root.path().join("work");
        // The commit needs an identity; a test machine may have none.
        unsafe {
            std::env::set_var("GIT_AUTHOR_NAME", "t");
            std::env::set_var("GIT_AUTHOR_EMAIL", "t@t");
            std::env::set_var("GIT_COMMITTER_NAME", "t");
            std::env::set_var("GIT_COMMITTER_EMAIL", "t@t");
        }
        let submit = |entry: &Entry| {
            clone_index(&work, &text(&upstream))
                .and_then(|base| commit_and_push(&work, &base, entry, &text(&fork)))
        };
        let pushed_first = submit(&entry()).unwrap();
        assert_eq!(
            pushed_first,
            Pushed {
                base: "master".to_string(),
                branch: "cool_hud".to_string(),
                title: "Add cool_hud".to_string(),
                replaced: false,
            }
        );
        let pushed = || git(Some(&fork), &["show", "cool_hud:mods/cool_hud/0.2.0.json"]).unwrap();
        assert_eq!(pushed() + "\n", entry().to_file_text());
        let message = || git(Some(&fork), &["log", "-1", "--format=%s|%b", "cool_hud"]).unwrap();
        assert_eq!(message(), "Add cool_hud|cool_hud 0.2.0");

        // A release redone before its merge replaces the branch of its pull request.
        fs::remove_dir_all(&work).unwrap();
        let mut redone = entry();
        redone.description = "redone".to_string();
        assert!(submit(&redone).unwrap().replaced);
        assert_eq!(pushed() + "\n", redone.to_file_text());

        fs::remove_dir_all(&work).unwrap();
        git(
            Some(&upstream),
            &["fetch", "--quiet", &text(&fork), "cool_hud:master"],
        )
        .unwrap();
        let error = submit(&entry()).unwrap_err();
        assert_eq!(error, "cool_hud 0.2.0 is already in the index");

        // The next version, once 0.2.0 is indexed: the same branch, holding
        // only it, and a title that stays true as versions follow.
        fs::remove_dir_all(&work).unwrap();
        let mut next = entry();
        next.version = "0.3.0".to_string();
        let pushed_next = submit(&next).unwrap();
        assert_eq!(
            (
                pushed_next.branch.as_str(),
                pushed_next.title.as_str(),
                pushed_next.replaced
            ),
            ("cool_hud", "Update cool_hud", true)
        );
        assert_eq!(message(), "Update cool_hud|cool_hud 0.3.0");
        let files = git(
            Some(&fork),
            &["diff", "--name-only", "cool_hud~1", "cool_hud"],
        )
        .unwrap();
        assert_eq!(files, "mods/cool_hud/0.3.0.json");
    }

    #[test]
    fn reads_the_pull_request_template_on_one_line() {
        let index = tempfile::tempdir().unwrap();
        assert_eq!(pull_request_template(index.path()), "");

        fs::create_dir(index.path().join(".github")).unwrap();
        fs::write(
            index.path().join(".github/pull_request_template.md"),
            "Opening this pull request publishes its entries\nunder CC BY 4.0.\r\n",
        )
        .unwrap();

        assert_eq!(
            pull_request_template(index.path()),
            "Opening this pull request publishes its entries under CC BY 4.0."
        );
    }

    #[test]
    fn gives_the_gh_command_that_opens_the_pull_request() {
        let pushed = Pushed {
            base: "master".to_string(),
            branch: "cool_hud".to_string(),
            title: "Update cool_hud".to_string(),
            replaced: true,
        };

        assert_eq!(
            gh_pr_create(&pushed, "me", &entry()),
            "gh pr create --repo Tutez64/DRH-Mods-Index --base master --head me:cool_hud --title \"Update cool_hud\" --body \"cool_hud 0.2.0\""
        );
    }
}
