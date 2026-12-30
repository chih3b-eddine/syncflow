//! What the Files, Duplicates and Dashboard screens show, so both apps show the same.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use unicode_normalization::UnicodeNormalization;

/// A file of a sync folder on this device.
#[derive(Debug, Clone, PartialEq)]
pub struct OverviewFile {
    pub path: String,
    pub size: u64,
    pub mtime: f64,
    /// Content hash; equal hashes are duplicates.
    pub hash: String,
    /// Ids of the devices and drives that had this exact content at their last sync.
    pub synced_to: Vec<String>,
}

/// The kinds of file the Dashboard counts, in the order it shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, uniffi::Enum)]
pub enum FileKind {
    Videos,
    Photos,
    Music,
    Documents,
    Other,
}

/// How much of a device one kind of file takes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KindUsage {
    pub kind: FileKind,
    pub files: u64,
    pub bytes: u64,
}

/// What a device holds. Kinds it has none of are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Usage {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub kinds: Vec<KindUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SortBy {
    Name,
    /// By extension.
    Type,
    /// Newest first.
    Date,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DeviceFilter {
    On { id: String },
    NotOn { id: String },
    OnlyHere,
}

/// Where the Files screen is and how it is narrowed and ordered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileView {
    /// Empty for the sync folder itself.
    #[uniffi(default = "")]
    pub directory: String,
    /// Part of a file name; case and accents do not matter.
    #[uniffi(default = "")]
    pub query: String,
    #[uniffi(default = "")]
    pub extension: String,
    #[uniffi(default = None)]
    pub device: Option<DeviceFilter>,
    pub sort: SortBy,
}

/// A file or folder as listed.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_folder: bool,
    /// Always `Other` for a folder.
    pub kind: FileKind,
    /// Files inside it; 1 for a file.
    pub files: u64,
    pub size: u64,
    /// The newest one's, for a folder.
    pub mtime: f64,
    /// How many of those files each device has, by its id. Empty: they are only here.
    pub synced: HashMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Listing {
    /// Whether a search or filter is on: every match below the folder is then listed.
    pub filtered: bool,
    pub entries: Vec<Entry>,
}

/// Which copy of each file to keep when choosing for all groups at once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KeepRule {
    Newest,
    Shortest,
    Oldest,
    /// Prefer a copy outside this folder.
    Outside {
        folder: String,
    },
    Everything,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DuplicateCopy {
    pub path: String,
    pub mtime: f64,
    /// What the rule suggests. One copy of each group always stays.
    pub remove: bool,
}

/// Identical files, shortest path first.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DuplicateGroup {
    /// Of each copy.
    pub size: u64,
    pub copies: Vec<DuplicateCopy>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Duplicates {
    /// Largest saving first.
    pub groups: Vec<DuplicateGroup>,
    /// Top folders with the most copies, to offer as [`KeepRule::Outside`].
    pub folders: Vec<String>,
}

/// This device's files. Kept in the engine, so that a search does not have to
/// send thousands of files back and forth.
#[derive(Debug, Default, PartialEq, uniffi::Object)]
#[uniffi::export(Eq)]
pub struct FileList {
    pub files: Vec<OverviewFile>,
}

// Times come from the disk, never NaN.
impl Eq for FileList {}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// In lowercase, without the dot; empty if there is none, as for `.profile`.
fn extension_of(path: &str) -> String {
    match file_name(path).rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

#[uniffi::export]
pub fn kind_of(path: &str) -> FileKind {
    match extension_of(path).as_str() {
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "3gp" => FileKind::Videos,
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "webp" | "raw" | "dng" => {
            FileKind::Photos
        }
        "mp3" | "m4a" | "aac" | "flac" | "wav" | "ogg" | "opus" => FileKind::Music,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv"
        | "pages" | "key" | "numbers" => FileKind::Documents,
        _ => FileKind::Other,
    }
}

/// For comparing names: "Été" and "ete" are the same, however the disk spells the accents.
fn fold(name: &str) -> String {
    name.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_lowercase()
}

/// Most frequent first.
fn by_count(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let mut names: Vec<_> = counts.into_iter().collect();
    names.sort_by_key(|(_, count)| Reverse(*count));
    names.into_iter().map(|(name, _)| name).collect()
}

/// Totals for the Dashboard, from each file's path and size.
impl Usage {
    /// Count another folder too.
    pub(crate) fn add(&mut self, other: &Usage) {
        self.files += other.files;
        self.folders += other.folders;
        self.bytes += other.bytes;
        for kind in &other.kinds {
            match self.kinds.iter_mut().find(|own| own.kind == kind.kind) {
                Some(own) => {
                    own.files += kind.files;
                    own.bytes += kind.bytes;
                }
                None => self.kinds.push(kind.clone()),
            }
        }
        self.kinds.sort_by_key(|kind| kind.kind);
    }
}

pub(crate) fn usage<'a>(files: impl Iterator<Item = (&'a str, u64)>) -> Usage {
    let mut total = Usage::default();
    let mut folders = BTreeSet::new();
    let mut kinds: BTreeMap<FileKind, (u64, u64)> = BTreeMap::new();
    for (path, size) in files {
        total.files += 1;
        total.bytes += size;
        folders.extend(path.match_indices('/').map(|(end, _)| &path[..end]));
        let kind = kinds.entry(kind_of(path)).or_default();
        kind.0 += 1;
        kind.1 += size;
    }
    total.folders = folders.len() as u64;
    total.kinds = kinds
        .into_iter()
        .map(|(kind, (files, bytes))| KindUsage { kind, files, bytes })
        .collect();
    total
}

/// The ignored files setting: patterns separated by commas or lines.
pub(crate) fn ignored_patterns(setting: &str) -> Vec<String> {
    setting
        .split([',', '\n'])
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(str::to_string)
        .collect()
}

impl FileView {
    fn is_filtered(&self) -> bool {
        !self.query.trim().is_empty() || !self.extension.is_empty() || self.device.is_some()
    }
}

impl Entry {
    fn new(path: &str, is_folder: bool) -> Self {
        Entry {
            name: file_name(path).to_string(),
            path: path.to_string(),
            is_folder,
            kind: if is_folder {
                FileKind::Other
            } else {
                kind_of(path)
            },
            files: 0,
            size: 0,
            mtime: f64::MIN,
            synced: HashMap::new(),
        }
    }

    fn add(&mut self, file: &OverviewFile) {
        self.files += 1;
        self.size += file.size;
        self.mtime = self.mtime.max(file.mtime);
        for id in &file.synced_to {
            *self.synced.entry(id.clone()).or_default() += 1;
        }
    }
}

fn sort(entries: &mut Vec<Entry>, by: SortBy) {
    // Folding is slow, so do it once per name.
    let mut keyed: Vec<_> = std::mem::take(entries)
        .into_iter()
        .map(|entry| {
            let kind = match by {
                SortBy::Type if !entry.is_folder => extension_of(&entry.name),
                _ => String::new(),
            };
            (!entry.is_folder, kind, fold(&entry.name), entry)
        })
        .collect();
    keyed.sort_by(|a, b| {
        let newest = match by {
            SortBy::Date => b.3.mtime.total_cmp(&a.3.mtime),
            _ => std::cmp::Ordering::Equal,
        };
        (a.0, &a.1)
            .cmp(&(b.0, &b.1))
            .then(newest)
            .then_with(|| (&a.2, &a.3.path).cmp(&(&b.2, &b.3.path)))
    });
    entries.extend(keyed.into_iter().map(|(.., entry)| entry));
}

/// The copy `rule` keeps, or none to keep all.
fn kept<'a>(group: &[&'a OverviewFile], rule: &KeepRule) -> Option<&'a OverviewFile> {
    let first = group.first().copied();
    // On a tie, the shortest path stays.
    let best = |newest: bool| {
        group.iter().copied().reduce(|best, file| {
            let better = if newest {
                file.mtime > best.mtime
            } else {
                file.mtime < best.mtime
            };
            if better {
                file
            } else {
                best
            }
        })
    };
    match rule {
        KeepRule::Everything => None,
        KeepRule::Shortest => first,
        KeepRule::Newest => best(true),
        KeepRule::Oldest => best(false),
        KeepRule::Outside { folder } => {
            let prefix = format!("{folder}/");
            let outside = group.iter().find(|file| !file.path.starts_with(&prefix));
            outside.copied().or(first)
        }
    }
}

#[uniffi::export]
impl FileList {
    /// The folder's contents, or every matching file in and below it.
    pub fn list(&self, view: &FileView) -> Listing {
        let prefix = match view.directory.as_str() {
            "" => String::new(),
            directory => format!("{directory}/"),
        };
        let inside = self
            .files
            .iter()
            .filter_map(|file| Some((file, file.path.strip_prefix(&prefix)?)));
        let filtered = view.is_filtered();
        let mut entries: Vec<Entry> = if filtered {
            let query = fold(view.query.trim());
            inside
                .filter(|(file, _)| fold(file_name(&file.path)).contains(&query))
                .filter(|(file, _)| {
                    view.extension.is_empty() || extension_of(&file.path) == view.extension
                })
                .filter(|(file, _)| match &view.device {
                    None => true,
                    Some(DeviceFilter::On { id }) => file.synced_to.contains(id),
                    Some(DeviceFilter::NotOn { id }) => !file.synced_to.contains(id),
                    Some(DeviceFilter::OnlyHere) => file.synced_to.is_empty(),
                })
                .map(|(file, _)| {
                    let mut entry = Entry::new(&file.path, false);
                    entry.add(file);
                    entry
                })
                .collect()
        } else {
            let mut listed: BTreeMap<&str, Entry> = BTreeMap::new();
            for (file, below) in inside {
                let (name, is_folder) = match below.split_once('/') {
                    Some((folder, _)) => (folder, true),
                    None => (below, false),
                };
                listed
                    .entry(name)
                    .or_insert_with(|| Entry::new(&format!("{prefix}{name}"), is_folder))
                    .add(file);
            }
            listed.into_values().collect()
        };
        sort(&mut entries, view.sort);
        Listing { filtered, entries }
    }

    /// The extensions present, most common first.
    pub fn extensions(&self) -> Vec<String> {
        by_count(
            self.files
                .iter()
                .map(|file| extension_of(&file.path))
                .filter(|extension| !extension.is_empty()),
        )
    }

    /// Identical files, and which copies `rule` would remove.
    pub fn duplicates(&self, rule: &KeepRule) -> Duplicates {
        let mut by_hash: BTreeMap<&str, Vec<&OverviewFile>> = BTreeMap::new();
        for file in self.files.iter().filter(|file| file.size > 0) {
            by_hash.entry(&file.hash).or_default().push(file);
        }
        let mut groups: Vec<_> = by_hash
            .into_values()
            .filter(|group| group.len() > 1)
            .collect();
        for group in &mut groups {
            group.sort_by_key(|file| (file.path.chars().count(), &file.path));
        }
        groups.sort_by_key(|group| {
            let saving = group[0].size.saturating_mul(group.len() as u64 - 1);
            (Reverse(saving), &group[0].path)
        });
        let mut folders = by_count(
            groups
                .iter()
                .flatten()
                .filter_map(|file| Some(file.path.split_once('/')?.0.to_string())),
        );
        folders.truncate(3);
        let groups = groups
            .iter()
            .map(|group| {
                let kept = kept(group, rule).map(|file| &file.path);
                DuplicateGroup {
                    size: group[0].size,
                    copies: group
                        .iter()
                        .map(|file| DuplicateCopy {
                            path: file.path.clone(),
                            mtime: file.mtime,
                            remove: kept.is_some_and(|path| path != &file.path),
                        })
                        .collect(),
                }
            })
            .collect();
        Duplicates { groups, folders }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, hash: &str, mtime: f64, synced_to: &[&str]) -> OverviewFile {
        OverviewFile {
            path: path.to_string(),
            size: 5,
            mtime,
            hash: hash.to_string(),
            synced_to: synced_to.iter().map(|id| id.to_string()).collect(),
        }
    }

    fn list(files: &[(&str, &str, f64, &[&str])]) -> FileList {
        FileList {
            files: files
                .iter()
                .map(|(path, hash, mtime, synced)| file(path, hash, *mtime, synced))
                .collect(),
        }
    }

    fn view() -> FileView {
        FileView {
            directory: String::new(),
            query: String::new(),
            extension: String::new(),
            device: None,
            sort: SortBy::Name,
        }
    }

    fn paths(files: &FileList, view: FileView) -> Vec<String> {
        let entries = files.list(&view).entries;
        entries.into_iter().map(|entry| entry.path).collect()
    }

    #[test]
    fn folders_come_first_and_sum_up_their_files() {
        let files = list(&[
            ("b.txt", "1", 1.0, &[]),
            ("docs/a.txt", "2", 2.0, &["ssd"]),
            ("docs/sub/c.txt", "3", 3.0, &[]),
        ]);
        let top = files.list(&view());
        assert!(!top.filtered);
        let docs = &top.entries[0];
        assert_eq!((docs.name.as_str(), docs.is_folder), ("docs", true));
        assert_eq!((docs.files, docs.size, docs.mtime), (2, 10, 3.0));
        assert_eq!(docs.synced, HashMap::from([("ssd".to_string(), 1)]));
        assert_eq!(top.entries[1].kind, FileKind::Documents);

        let mut inside = view();
        inside.directory = "docs".to_string();
        assert_eq!(paths(&files, inside), ["docs/sub", "docs/a.txt"]);
    }

    #[test]
    fn a_search_looks_below_the_folder_and_ignores_case_and_accents() {
        // The second name spells its accents with separate characters, as a Mac may.
        let files = list(&[
            ("a/Été.txt", "1", 1.0, &[]),
            ("b/e\u{301}te\u{301}.jpg", "2", 1.0, &[]),
            ("ete/other.txt", "3", 1.0, &[]),
        ]);
        for query in ["ete", "ÉTÉ", " été "] {
            let mut search = view();
            search.query = query.to_string();
            assert!(files.list(&search).filtered);
            assert_eq!(
                paths(&files, search),
                ["b/e\u{301}te\u{301}.jpg", "a/Été.txt"]
            );
        }
    }

    #[test]
    fn filters_and_orders() {
        let files = list(&[
            ("a.txt", "1", 1.0, &[]),
            ("b.mp3", "2", 2.0, &[]),
            ("c.txt", "3", 3.0, &["ssd"]),
        ]);
        let with = |change: &dyn Fn(&mut FileView)| {
            let mut changed = view();
            change(&mut changed);
            paths(&files, changed)
        };
        let id = || "ssd".to_string();
        assert_eq!(with(&|v| v.extension = "txt".into()), ["a.txt", "c.txt"]);
        assert_eq!(
            with(&|v| v.device = Some(DeviceFilter::On { id: id() })),
            ["c.txt"]
        );
        assert_eq!(
            with(&|v| v.device = Some(DeviceFilter::NotOn { id: id() })),
            ["a.txt", "b.mp3"]
        );
        assert_eq!(
            with(&|v| v.device = Some(DeviceFilter::OnlyHere)),
            ["a.txt", "b.mp3"]
        );
        assert_eq!(
            with(&|v| v.sort = SortBy::Type),
            ["b.mp3", "a.txt", "c.txt"]
        );
        assert_eq!(
            with(&|v| v.sort = SortBy::Date),
            ["c.txt", "b.mp3", "a.txt"]
        );
        assert_eq!(files.extensions(), ["txt", "mp3"]);
    }

    #[test]
    fn accented_names_sort_beside_plain_ones() {
        let files = list(&[
            ("zoo.txt", "1", 1.0, &[]),
            ("Été.txt", "2", 1.0, &[]),
            ("eau.txt", "3", 1.0, &[]),
        ]);
        assert_eq!(paths(&files, view()), ["eau.txt", "Été.txt", "zoo.txt"]);
    }

    #[test]
    fn keep_rules_always_keep_one_copy() {
        let files = list(&[
            ("copies/a.txt", "same", 2.0, &[]),
            ("a.txt", "same", 1.0, &[]),
            ("b.txt", "other", 1.0, &[]),
        ]);
        let removed = |rule: KeepRule| -> Vec<String> {
            let found = files.duplicates(&rule);
            assert_eq!(found.groups.len(), 1);
            assert_eq!(found.groups[0].copies[0].path, "a.txt");
            assert_eq!(found.folders, ["copies"]);
            let copies = found.groups[0].copies.iter();
            copies
                .filter(|copy| copy.remove)
                .map(|copy| copy.path.clone())
                .collect()
        };
        let outside = |folder: &str| KeepRule::Outside {
            folder: folder.to_string(),
        };
        assert_eq!(removed(KeepRule::Shortest), ["copies/a.txt"]);
        assert_eq!(removed(KeepRule::Newest), ["a.txt"]);
        assert_eq!(removed(KeepRule::Oldest), ["copies/a.txt"]);
        assert_eq!(removed(outside("copies")), ["copies/a.txt"]);
        assert!(removed(KeepRule::Everything).is_empty());

        // With every copy inside the folder, one still stays.
        let all_inside = list(&[("c/a.txt", "s", 1.0, &[]), ("c/b.txt", "s", 1.0, &[])]);
        let group = &all_inside.duplicates(&outside("c")).groups[0];
        assert_eq!(group.copies.iter().filter(|copy| !copy.remove).count(), 1);
    }

    #[test]
    fn empty_files_are_not_duplicates_and_large_savings_come_first() {
        let mut files = list(&[
            ("a1", "a", 1.0, &[]),
            ("a2", "a", 1.0, &[]),
            ("b1", "b", 1.0, &[]),
            ("b2", "b", 1.0, &[]),
            ("empty1", "c", 1.0, &[]),
            ("empty2", "c", 1.0, &[]),
        ]);
        files.files[2].size = 100;
        files.files[3].size = 100;
        files.files[4].size = 0;
        files.files[5].size = 0;
        let found = files.duplicates(&KeepRule::Newest);
        let sizes: Vec<u64> = found.groups.iter().map(|group| group.size).collect();
        assert_eq!(sizes, [100, 5]);
    }

    #[test]
    fn usage_counts_files_folders_and_kinds() {
        let seen = usage([("a/b/film.MP4", 10), ("a/song.mp3", 5), (".profile", 1)].into_iter());
        assert_eq!((seen.files, seen.folders, seen.bytes), (3, 2, 16));
        let kinds: Vec<_> = seen
            .kinds
            .iter()
            .map(|kind| (kind.kind, kind.files, kind.bytes))
            .collect();
        assert_eq!(
            kinds,
            [
                (FileKind::Videos, 1, 10),
                (FileKind::Music, 1, 5),
                (FileKind::Other, 1, 1)
            ]
        );
    }

    #[test]
    fn ignored_files_setting_is_split_and_trimmed() {
        assert_eq!(
            ignored_patterns(" *.tmp, cache/*,,\n*.part "),
            ["*.tmp", "cache/*", "*.part"]
        );
        assert!(ignored_patterns(" , ").is_empty());
    }
}
