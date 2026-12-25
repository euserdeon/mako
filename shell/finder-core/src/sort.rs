//! Natural (numeric-aware, case-insensitive) sorting for Finder entries.

use std::cmp::Ordering;

use crate::model::{FileEntry, SortColumn, SortOrder};
use crate::tags::TagColor;

/// Compares two strings using Finder-style natural ordering (`"file2.txt" < "file10.txt"`),
/// case-insensitively with deterministic tie-breaking.
pub fn compare_natural(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ia = 0usize;
    let mut ib = 0usize;

    while ia < ab.len() && ib < bb.len() {
        let ca = ab[ia];
        let cb = bb[ib];

        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            // Skip leading zeros while tracking run lengths for tie-break.
            let start_a = ia;
            let start_b = ib;
            while ia < ab.len() && ab[ia] == b'0' {
                ia += 1;
            }
            while ib < bb.len() && bb[ib] == b'0' {
                ib += 1;
            }
            let nz_a = ia;
            let nz_b = ib;
            while ia < ab.len() && ab[ia].is_ascii_digit() {
                ia += 1;
            }
            while ib < bb.len() && bb[ib].is_ascii_digit() {
                ib += 1;
            }
            let len_a = ia - nz_a;
            let len_b = ib - nz_b;
            match len_a.cmp(&len_b) {
                Ordering::Equal => {
                    let cmp = ab[nz_a..ia].cmp(&bb[nz_b..ib]);
                    if cmp != Ordering::Equal {
                        return cmp;
                    }
                    // Equal numeric value: prefer fewer leading zeros deterministically.
                    let z_cmp = (nz_a - start_a).cmp(&(nz_b - start_b));
                    if z_cmp != Ordering::Equal {
                        return z_cmp;
                    }
                }
                non_eq => return non_eq,
            }
        } else {
            let la = ca.to_ascii_lowercase();
            let lb = cb.to_ascii_lowercase();
            if la != lb {
                return la.cmp(&lb);
            }
            ia += 1;
            ib += 1;
        }
    }

    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

/// Sorts `entries` in place according to `column`, `order`, and `folders_first`.
pub fn sort_entries(
    entries: &mut [FileEntry],
    column: SortColumn,
    order: SortOrder,
    folders_first: bool,
) {
    entries.sort_by(|a, b| {
        if folders_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }

        let primary = match column {
            SortColumn::Name => compare_natural(&a.name, &b.name),
            SortColumn::Size => {
                // A folder has a size once it was measured; until then it comes before all files.
                let known = |entry: &FileEntry| {
                    (!entry.is_dir || entry.size_bytes > 0).then_some(entry.size_bytes)
                };
                known(a).cmp(&known(b))
            }
            SortColumn::Kind => compare_natural(&a.kind_label, &b.kind_label),
            SortColumn::Modified => a.modified_unix_secs.cmp(&b.modified_unix_secs),
            SortColumn::DateAdded => a.added_unix_secs().cmp(&b.added_unix_secs()),
            SortColumn::LastOpened => a.accessed_unix_secs.cmp(&b.accessed_unix_secs),
            SortColumn::Tags => {
                let first = |entry: &FileEntry| {
                    TagColor::ALL.iter().position(|color| entry.tags.contains(color)).unwrap_or(usize::MAX)
                };
                first(a).cmp(&first(b))
            }
        };

        let ordered = match order {
            SortOrder::Asc => primary,
            SortOrder::Desc => primary.reverse(),
        };

        ordered.then_with(|| compare_natural(&a.name, &b.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileKind, SpecialFolderGlyph};
    use std::path::PathBuf;

    fn make_entry(name: &str, is_dir: bool, size: u64, modified: i64) -> FileEntry {
        FileEntry {
            name: name.to_string(),
            path: PathBuf::from(name),
            is_dir,
            is_hidden: false,
            is_symlink: false,
            size_bytes: size,
            modified_unix_secs: modified,
            created_unix_secs: modified,
            accessed_unix_secs: 0,
            extension: String::new(),
            kind: if is_dir {
                FileKind::Folder
            } else {
                FileKind::Text
            },
            kind_label: if is_dir {
                "Folder".to_string()
            } else {
                "Plain Text".to_string()
            },
            folder_glyph: SpecialFolderGlyph::Generic,
            tags: Vec::new(),
            drive_total_bytes: None,
            drive_free_bytes: None,
        }
    }

    #[test]
    fn natural_ordering_handles_numbers_and_case() {
        let mut names = vec!["file10.txt", "file2.txt", "File1.txt", "file20.txt", "file03.txt"];
        names.sort_by(|a, b| compare_natural(a, b));
        assert_eq!(
            names,
            vec!["File1.txt", "file2.txt", "file03.txt", "file10.txt", "file20.txt"]
        );
    }

    #[test]
    fn sort_entries_respects_folders_first_and_direction() {
        let mut entries = vec![
            make_entry("zebra.txt", false, 100, 10),
            make_entry("Alpha", true, 0, 5),
            make_entry("beta.txt", false, 500, 20),
            make_entry("Docs", true, 0, 30),
        ];

        sort_entries(&mut entries, SortColumn::Name, SortOrder::Asc, true);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Docs", "beta.txt", "zebra.txt"]);

        sort_entries(&mut entries, SortColumn::Size, SortOrder::Desc, true);
        let names_desc: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names_desc, vec!["Alpha", "Docs", "beta.txt", "zebra.txt"]);
    }
}
