//! Names of the copies kept when a file changed on two devices
//! (`<name>.syncflow-conflict-<time>.<ext>`).

/// The path a conflict copy was made for, or `None` for any other file.
pub(crate) fn original_of(relative_path: &str) -> Option<String> {
    let (parent, name) = match relative_path.rfind('/') {
        Some(index) => (&relative_path[..index], &relative_path[index + 1..]),
        None => ("", relative_path),
    };
    let marker = ".syncflow-conflict-";
    let marker_index = name.find(marker)?;
    let stem = &name[..marker_index];
    if stem.is_empty() {
        return None;
    }
    let rest = &name[marker_index + marker.len()..];
    // The time has a dot of its own, so the extension starts after its final `Z`.
    let time_end = rest.find('Z')?;
    let suffix = rest[time_end..]
        .find('.')
        .map_or("", |dot| &rest[time_end + dot..]);
    let original_name = format!("{stem}{suffix}");
    Some(if parent.is_empty() {
        original_name
    } else {
        format!("{parent}/{original_name}")
    })
}

/// `dir/name.ext` becomes `dir/name.syncflow-conflict-<stamp>.ext`.
pub(crate) fn conflict_relative_path(relative_path: &str, stamp: &str) -> String {
    let (parent, name) = match relative_path.rfind('/') {
        Some(index) => (&relative_path[..index], &relative_path[index + 1..]),
        None => ("", relative_path),
    };
    let (stem, suffix) = match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    };
    let conflict_name = format!("{stem}.syncflow-conflict-{stamp}{suffix}");
    if parent.is_empty() {
        conflict_name
    } else {
        format!("{parent}/{conflict_name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_names_follow_stem_suffix_rules() {
        assert_eq!(
            conflict_relative_path("docs/report.pdf", "STAMP"),
            "docs/report.syncflow-conflict-STAMP.pdf"
        );
        assert_eq!(
            conflict_relative_path("archive.tar.gz", "STAMP"),
            "archive.tar.syncflow-conflict-STAMP.gz"
        );
        assert_eq!(
            conflict_relative_path(".hidden", "STAMP"),
            ".hidden.syncflow-conflict-STAMP"
        );
        assert_eq!(
            conflict_relative_path("README", "STAMP"),
            "README.syncflow-conflict-STAMP"
        );
    }

    #[test]
    fn a_copy_leads_back_to_its_file() {
        for path in ["docs/report.pdf", "archive.tar.gz", "README"] {
            let copy = conflict_relative_path(path, "20261222T043000.123Z");
            assert_eq!(original_of(&copy).as_deref(), Some(path));
        }
        assert_eq!(original_of("docs/report.pdf"), None);
    }
}
