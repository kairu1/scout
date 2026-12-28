//! Looking into a folder: what a search that is a path shows.
//!
//! Owns: telling a path from a search, reading one folder from the disk,
//! narrowing and ordering its entries, and the text that goes into one.
//! Refuses to know about: the database (it is handed a lookup), drawing,
//! and keys.
//! Exposes: `split`, `Listing`, `RowLookup`, `NO_ROW`.
//!
//! One level only, straight from the disk: the ignore rules, `--hidden`
//! and the index have no say in what is shown.

use std::path::Path;

use crate::search::{CandidateRow, Ranked};

/// The row id of an entry the index does not hold. No row has it, so
/// crediting a visit to it changes nothing.
pub const NO_ROW: i64 = 0;

/// What the index knows about a path, if anything.
pub type RowLookup<'a> = dyn Fn(&str) -> Option<CandidateRow> + 'a;

/// A search text that is a path, cut after its last slash: the folder as
/// typed and the beginning of a name in it. `None` for any other search.
pub fn split(query: &str) -> Option<(&str, &str)> {
    if query == "~" {
        return Some(("~", ""));
    }
    if !query.starts_with('/') && !query.starts_with("~/") {
        return None;
    }
    let slash = query.rfind('/')?;
    Some(query.split_at(slash + 1))
}

/// One folder as it was when it was read.
#[derive(Debug)]
pub struct Listing {
    /// The folder as typed; reading it again is only needed when this
    /// changes.
    pub typed: String,
    /// Where that really is, with links resolved, as the index stores it.
    pub folder: String,
    /// Why it could not be read, for the results pane.
    pub refused: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    row: CandidateRow,
    name: String,
    is_dir: bool,
}

impl Listing {
    /// Read the folder `typed` names. `None` when there is no such folder:
    /// then the text is an ordinary search.
    pub fn read(typed: &str, home: &str, row_of: &RowLookup<'_>) -> Option<Listing> {
        let path = match typed.strip_prefix('~') {
            Some(rest) => format!("{home}{rest}"),
            None => typed.to_string(),
        };
        let resolved = Path::new(&path).canonicalize();
        let folder = match &resolved {
            Ok(real) if real.is_dir() => real.to_str()?.to_string(),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => path,
            _ => return None,
        };
        let mut listing =
            Listing { typed: typed.to_string(), folder, refused: None, entries: Vec::new() };
        match std::fs::read_dir(&listing.folder) {
            Ok(entries) => {
                let base = listing.folder.trim_end_matches('/').to_string();
                listing.entries =
                    entries.flatten().filter_map(|e| Entry::new(&base, &e, row_of)).collect();
            }
            Err(err) => listing.refused = Some(format!("cannot read this folder: {err}")),
        }
        Some(listing)
    }

    /// How many entries the folder has.
    pub fn total(&self) -> usize {
        self.entries.len()
    }

    /// The entries whose name holds `typed`, best first: names that begin
    /// with it, then the visible before the hidden (unless a dot was
    /// typed), folders before files, and by name.
    pub fn narrow(&self, typed: &str) -> Vec<Ranked> {
        let needle: Vec<char> = typed.chars().collect();
        let dot_typed = typed.starts_with('.');
        let mut found: Vec<(&Entry, usize)> = self
            .entries
            .iter()
            .filter_map(|entry| Some((entry, position(&entry.name, &needle)?)))
            .collect();
        found.sort_by_cached_key(|(entry, at)| {
            let hidden = entry.name.starts_with('.') && !dot_typed;
            (*at > 0, hidden, !entry.is_dir, entry.name.to_lowercase(), entry.name.clone())
        });
        let name_starts = self.folder.trim_end_matches('/').chars().count() + 1;
        found
            .into_iter()
            .map(|(entry, at)| {
                let first = (name_starts + at) as u32;
                Ranked {
                    id: entry.row.id,
                    path: entry.row.path.clone(),
                    rank: 0.0,
                    s_now: 0.0,
                    visits_total: entry.row.visits_total,
                    match_indices: (first..first + needle.len() as u32).collect(),
                    worst_finding: entry.row.worst_finding,
                }
            })
            .collect()
    }

    /// The search text that names `path`, an entry of this folder; with a
    /// slash after a folder, so that it is looked into.
    pub fn text_for(&self, path: &str) -> Option<String> {
        let entry = self.entries.iter().find(|e| e.row.path == path)?;
        let slash = if self.typed.ends_with('/') { "" } else { "/" };
        let end = if entry.is_dir { "/" } else { "" };
        Some(format!("{}{slash}{}{end}", self.typed, entry.name))
    }
}

impl Entry {
    /// `None` for a name scout could not hand on: not UTF-8, or holding a
    /// newline, as in the index.
    fn new(base: &str, entry: &std::fs::DirEntry, row_of: &RowLookup<'_>) -> Option<Entry> {
        let name = entry.file_name().into_string().ok()?;
        if name.contains('\n') {
            return None;
        }
        let is_dir = match entry.file_type().ok()? {
            kind if kind.is_symlink() => entry.path().is_dir(),
            kind => kind.is_dir(),
        };
        let path = format!("{base}/{name}");
        let row = row_of(&path).unwrap_or(CandidateRow {
            id: NO_ROW,
            path,
            s_stored: 0.0,
            last_update: 0,
            visits_total: 0,
            worst_finding: 0,
        });
        Some(Entry { row, name, is_dir })
    }
}

/// Where `needle` starts in `name`, in characters and whatever the case.
fn position(name: &str, needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let name: Vec<char> = name.chars().collect();
    name.windows(needle.len()).position(|part| {
        part.iter().zip(needle).all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(std::path::PathBuf);

    impl Tree {
        fn new(tag: &str) -> Tree {
            let dir =
                std::env::temp_dir().join(format!("scout-browse-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for sub in ["alpha/inner", "Beta", ".hidden", "project-old"] {
                std::fs::create_dir_all(dir.join(sub)).unwrap();
            }
            for file in ["a.txt", ".env", "old-project.md", "two\nlines"] {
                std::fs::write(dir.join(file), "").unwrap();
            }
            Tree(dir.canonicalize().unwrap())
        }

        fn text(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn read(&self, typed: &str) -> Option<Listing> {
            Listing::read(typed, self.text(), &|_| None)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(listing: &Listing, typed: &str) -> Vec<String> {
        let name = |r: Ranked| r.path.rsplit('/').next().unwrap().to_string();
        listing.narrow(typed).into_iter().map(name).collect()
    }

    #[test]
    fn only_a_path_from_the_root_or_home_is_browsed() {
        assert_eq!(split("/"), Some(("/", "")));
        assert_eq!(split("/srv/we"), Some(("/srv/", "we")));
        assert_eq!(split("~/.claude/"), Some(("~/.claude/", "")));
        assert_eq!(split("~"), Some(("~", "")));
        for search in ["", "srv/web", "~old", "a /b", ".claude/projects"] {
            assert_eq!(split(search), None, "{search}");
        }
    }

    #[test]
    fn a_folder_shows_one_level_hidden_included_folders_first() {
        let tree = Tree::new("level");
        let listing = tree.read("~/").unwrap();
        assert_eq!(
            names(&listing, ""),
            ["alpha", "Beta", "project-old", "a.txt", "old-project.md", ".hidden", ".env"]
        );
        assert_eq!(listing.total(), 7, "a name with a newline is left out");
    }

    #[test]
    fn typing_on_narrows_by_name() {
        let tree = Tree::new("narrow");
        let listing = tree.read("~/").unwrap();
        assert_eq!(names(&listing, "project"), ["project-old", "old-project.md"]);
        assert_eq!(names(&listing, "bet"), ["Beta"], "whatever the case");
        assert_eq!(names(&listing, "."), [".hidden", ".env", "a.txt", "old-project.md"]);
        assert!(names(&listing, "inner").is_empty(), "never a level below");
        let hit = &listing.narrow("project")[1];
        let marked: String =
            hit.match_indices.iter().map(|&i| hit.path.chars().nth(i as usize).unwrap()).collect();
        assert_eq!(marked, "project");
    }

    #[test]
    fn going_in_keeps_what_was_typed() {
        let tree = Tree::new("enter");
        let text = |typed: &str, name: &str| {
            let listing = tree.read(typed).unwrap();
            listing.text_for(&format!("{}/{name}", tree.text()))
        };
        assert_eq!(text("~/", "alpha").as_deref(), Some("~/alpha/"));
        assert_eq!(text("~", "alpha").as_deref(), Some("~/alpha/"));
        assert_eq!(text("~/", "a.txt").as_deref(), Some("~/a.txt"));
        assert_eq!(text("~/", "gone"), None);
    }

    #[test]
    fn no_such_folder_is_an_ordinary_search() {
        let tree = Tree::new("none");
        assert!(tree.read("~/nothing/").is_none());
        assert!(tree.read("~/a.txt/").is_none(), "a file is not a folder");
    }

    #[test]
    fn an_entry_the_index_holds_keeps_its_row() {
        let tree = Tree::new("row");
        let known = format!("{}/.env", tree.text());
        let row_of = |path: &str| {
            (path == known).then(|| CandidateRow {
                id: 7,
                path: path.to_string(),
                s_stored: 1.0,
                last_update: 1,
                visits_total: 3,
                worst_finding: 2,
            })
        };
        let listing = Listing::read("~/", tree.text(), &row_of).unwrap();
        let env = &listing.narrow(".env")[0];
        assert_eq!((env.id, env.worst_finding), (7, 2));
        assert_eq!(listing.narrow("a.txt")[0].id, NO_ROW);
    }
}
