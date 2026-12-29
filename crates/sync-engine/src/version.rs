//! Whether a release is newer than the one installed.

use std::cmp::Ordering;

/// One part of a prerelease: numbers come before words, as in semantic versioning.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Number(u64),
    Word(&'a str),
}

/// `1.2.3-rc.1`, with or without `v` in front, as numbers and prerelease.
fn parse(version: &str) -> Option<([u64; 3], Vec<Part<'_>>)> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split('+').next()?;
    let (numbers, tag) = match version.split_once('-') {
        Some((numbers, tag)) => (numbers, Some(tag)),
        None => (version, None),
    };
    let numbers: Vec<u64> = numbers
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let tag = tag.map_or(Vec::new(), |tag| {
        tag.split('.')
            .map(|part| part.parse().map_or(Part::Word(part), Part::Number))
            .collect()
    });
    Some((numbers.try_into().ok()?, tag))
}

/// `false` when either cannot be read.
#[uniffi::export]
pub fn is_newer(candidate: &str, installed: &str) -> bool {
    let (Some((new, new_tag)), Some((old, old_tag))) = (parse(candidate), parse(installed)) else {
        return false;
    };
    // With equal numbers, a release comes after its prereleases.
    new.cmp(&old)
        .then_with(|| match (new_tag.is_empty(), old_tag.is_empty()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => new_tag.cmp(&old_tag),
        })
        .is_gt()
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn newer_versions() {
        // From oldest to newest.
        let versions = [
            "0.9.0",
            "1.0.0-beta.4",
            "1.0.0-rc.1",
            "1.0.0-rc.1.1",
            "1.0.0-rc.9",
            "1.0.0-rc.10",
            "v1.0.0",
            "1.9.0",
            "1.10.0",
        ];
        for (i, old) in versions.iter().enumerate() {
            for (j, new) in versions.iter().enumerate() {
                assert_eq!(is_newer(new, old), j > i, "{new} over {old}");
            }
        }
        assert!(!is_newer("1.0.0+build2", "1.0.0"));
    }

    #[test]
    fn unreadable_versions_are_never_newer() {
        for bad in ["", "not-a-version", "2", "2.0", "2.0.0.0", "2.x.0"] {
            assert!(!is_newer(bad, "1.0.0"), "{bad}");
            assert!(!is_newer("2.0.0", bad), "{bad}");
        }
    }
}
