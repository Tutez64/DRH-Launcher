//! DRH previews: versions published to be tested before the next release,
//! tagged `V<N>-preview.<K>`. The launcher offers them only to the players
//! who turned them on in Settings.

/// A tag with a suffix after its number, which DRH's release workflow
/// publishes as a pre-release: `V21-preview.1`.
pub fn is_preview(version: &str) -> bool {
    version.trim().contains('-')
}

/// Where a DRH version stands among the others: `V21-preview.1`, then
/// `V21-preview.2`, then `V21`, then `V22-preview.1`. `None` for a tag of
/// another form.
pub fn rank(version: &str) -> Option<(u32, bool, u32)> {
    let version = version.trim().strip_prefix(['V', 'v'])?;
    let (number, suffix) = match version.split_once('-') {
        Some((number, suffix)) => (number, Some(suffix)),
        None => (version, None),
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = number.parse().ok()?;
    let Some(suffix) = suffix else {
        return Some((number, true, 0));
    };
    let preview = match suffix.strip_prefix("preview")? {
        "" => 0,
        rest => {
            let digits = rest.strip_prefix('.')?;
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            digits.parse().ok()?
        }
    };
    Some((number, false, preview))
}

/// `version` comes after `than`; false when either is of another form.
pub fn is_newer(version: &str, than: &str) -> bool {
    matches!((rank(version), rank(than)), (Some(version), Some(than)) if version > than)
}

/// Installing `target` over `active` leaves `previous` where it is, rather
/// than putting `active` in its place, when `active` is a preview and
/// `previous` the release kept to restore. The version to restore is the one
/// Home's Update would go back to, which it then reaches by swapping the
/// two, with nothing to download: the release, from one preview to the next,
/// and for an older release with `previews` off; the preview left, for an
/// older release with `previews` on. A newer release, as the one the preview
/// led to, makes the preview worth nothing: the release stays. Going to
/// `previous` itself swaps the two, as `Restore` does.
pub fn keeps_previous(active: &str, previous: &str, target: &str, previews: bool) -> bool {
    is_preview(active)
        && !is_preview(previous)
        && target.trim() != previous.trim()
        && (is_preview(target) || is_newer(target, active) || !previews)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_previews_from_releases() {
        assert!(is_preview("V21-preview.1"));
        assert!(!is_preview("V21"));
        assert!(!is_preview(" V21 "));
    }

    #[test]
    fn puts_previews_before_their_release() {
        let order = [
            "V20",
            "V21-preview",
            "V21-preview.1",
            "V21-preview.2",
            "V21-preview.10",
            "V21",
            "V22-preview.1",
        ];
        for pair in order.windows(2) {
            assert!(is_newer(pair[1], pair[0]), "{} after {}", pair[1], pair[0]);
            assert!(
                !is_newer(pair[0], pair[1]),
                "{} before {}",
                pair[0],
                pair[1]
            );
        }
        assert!(!is_newer("V21", "V21"));
    }

    #[test]
    fn ranks_no_tag_of_another_form() {
        for version in [
            "21",
            "V",
            "V+21",
            "V21-rc.1",
            "V21-preview.",
            "V21-preview.x",
            "Vx",
        ] {
            assert_eq!(rank(version), None, "{version}");
        }
        assert!(!is_newer("V22-rc.1", "V21"));
        assert!(!is_newer("V22", "test-3"));
    }

    #[test]
    fn keeps_the_release_to_restore_from_one_preview_to_the_next() {
        for previews in [true, false] {
            assert!(keeps_previous(
                "V21-preview.1",
                "V20",
                "V21-preview.2",
                previews
            ));
            // The release the previews led to: the preview is worth nothing.
            assert!(keeps_previous("V21-preview.2", "V20", "V21", previews));
            // Back to the release kept: the two swap, as Restore does.
            assert!(!keeps_previous("V21-preview.2", "V20", "V20", previews));
            // From a release, or with a preview kept: as usual.
            assert!(!keeps_previous("V20", "V19", "V21-preview.1", previews));
            assert!(!keeps_previous(
                "V21-preview.2",
                "V21-preview.1",
                "V21-preview.3",
                previews
            ));
        }
        // An older release: Update goes back to the latest release with
        // previews off, which stays, and to the preview with them on.
        assert!(keeps_previous("V21-preview.2", "V20", "V18", false));
        assert!(!keeps_previous("V21-preview.2", "V20", "V18", true));
    }
}
