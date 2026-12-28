//! What the walker leaves out: the user's `ignore` file, or the rules
//! compiled in from `examples/ignore` when there is none.
//!
//! Owns: finding the file, reading it, and answering "is this path left
//! out". Refuses to know about: git's own ignore files (the walker's
//! library handles those) and where the file lives (it is handed a chain).
//! Exposes: `IgnoreRules`, `BUILT_IN`.
//!
//! The syntax is gitignore's, rooted at `/` so that a rule means the same
//! in every tree, plus a leading `~/`. A line that does not parse is an
//! error: dropped silently, it would index what its author left out.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::platform::fs as pfs;
use crate::{Error, Result};

/// The rules that hold when the user has no file: the one the installers
/// put in place.
pub const BUILT_IN: &str = include_str!("../../examples/ignore");

/// Rules for every walk. Cheap to clone.
#[derive(Debug, Clone)]
pub struct IgnoreRules {
    matcher: Arc<Gitignore>,
    /// The file they came from; `None` for the built-in ones.
    pub source: Option<PathBuf>,
}

impl IgnoreRules {
    /// Rules that leave nothing out.
    pub fn none() -> IgnoreRules {
        IgnoreRules { matcher: Arc::new(Gitignore::empty()), source: None }
    }

    /// The first file of `chain` that exists, else the built-in rules. A
    /// symlink is passed over, as for the config.
    pub fn load(chain: &[PathBuf], home: &Path) -> Result<IgnoreRules> {
        for path in chain {
            let opened = pfs::open_nofollow(path)
                .map_err(|err| Error::io(format!("read {}", path.display()), err))?;
            let Some(file) = opened else { continue };
            let mut buf = Vec::new();
            file.take(pfs::OWN_FILE_CAP as u64 + 1)
                .read_to_end(&mut buf)
                .map_err(|err| Error::io(format!("read {}", path.display()), err))?;
            if buf.len() > pfs::OWN_FILE_CAP {
                return Err(Error::ConfigRefused(format!(
                    "{}: exceeds the 256 KiB cap",
                    path.display()
                )));
            }
            let text = String::from_utf8(buf).map_err(|_| {
                Error::ConfigRefused(format!("{}: not valid UTF-8", path.display()))
            })?;
            return IgnoreRules::parse(&text, home, Some(path.clone()));
        }
        IgnoreRules::parse(BUILT_IN, home, None)
    }

    /// Rules from the text of an ignore file.
    pub fn parse(text: &str, home: &Path, source: Option<PathBuf>) -> Result<IgnoreRules> {
        let invalid = |line: usize, err: ignore::Error| Error::IgnoreInvalid {
            path: source.clone().unwrap_or_else(|| "built-in rules".into()),
            line,
            message: err.to_string(),
        };
        let mut builder = GitignoreBuilder::new("/");
        for (i, line) in text.lines().enumerate() {
            builder.add_line(None, &from_home(line, home)).map_err(|err| invalid(i + 1, err))?;
        }
        let matcher = builder.build().map_err(|err| invalid(text.lines().count(), err))?;
        Ok(IgnoreRules { matcher: Arc::new(matcher), source })
    }

    /// How many lines are rules.
    pub fn len(&self) -> usize {
        self.matcher.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matcher.is_empty()
    }

    /// Whether the absolute `path` itself is left out. A walk asks at every
    /// level, so what is inside a folder that went is never asked about.
    pub fn leaves_out(&self, path: &Path, is_dir: bool) -> bool {
        self.matcher.matched(path, is_dir).is_ignore()
    }

    /// Whether `path` or a folder it is in, below `root`, is left out: for
    /// the target of a link, which no walk came down to.
    pub fn leaves_out_below(&self, root: &Path, path: &Path) -> bool {
        path.ancestors()
            .take_while(|folder| *folder != root)
            .enumerate()
            .any(|(up, folder)| self.leaves_out(folder, up > 0 || folder.is_dir()))
    }
}

/// `~/x` as a path from the root; a home folder with a star in its name is
/// still only that folder.
fn from_home(line: &str, home: &Path) -> String {
    let (keep, rule) = match line.strip_prefix('!') {
        Some(rule) => ("!", rule),
        None => ("", line),
    };
    let Some(rest) = rule.strip_prefix("~/") else { return line.to_string() };
    let mut out = String::from(keep);
    for c in home.display().to_string().trim_end_matches('/').chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('/');
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> IgnoreRules {
        IgnoreRules::parse(text, Path::new("/home/u"), None).unwrap()
    }

    #[test]
    fn a_name_holds_anywhere_and_a_path_only_there() {
        let r = rules(".git\n.cache/\n/var/cache/\n~/Downloads/\n");
        assert!(r.leaves_out(Path::new("/home/u/a/.git"), true));
        assert!(r.leaves_out(Path::new("/srv/wt/.git"), false), "a worktree's .git is a file");
        assert!(r.leaves_out(Path::new("/x/.cache"), true));
        assert!(!r.leaves_out(Path::new("/x/.cache"), false), "a trailing slash means folders");
        assert!(r.leaves_out(Path::new("/var/cache"), true));
        assert!(!r.leaves_out(Path::new("/srv/var/cache"), true));
        assert!(r.leaves_out(Path::new("/home/u/Downloads"), true));
        assert!(!r.leaves_out(Path::new("/home/v/Downloads"), true));
        assert!(!r.leaves_out(Path::new("/home/u/.claude"), true));
    }

    #[test]
    fn a_later_line_can_keep_what_an_earlier_one_left_out() {
        let r = rules("*.log\n!~/keep.log\n");
        assert!(r.leaves_out(Path::new("/home/u/a.log"), false));
        assert!(!r.leaves_out(Path::new("/home/u/keep.log"), false));
        assert!(r.leaves_out(Path::new("/srv/keep.log"), false));
    }

    #[test]
    fn a_home_folder_is_never_a_pattern() {
        let r = IgnoreRules::parse("~/x\n", Path::new("/home/[ab]*"), None).unwrap();
        assert!(r.leaves_out(Path::new("/home/[ab]*/x"), false));
        assert!(!r.leaves_out(Path::new("/home/abc/x"), false));
    }

    #[test]
    fn a_line_that_does_not_parse_is_named() {
        let err = IgnoreRules::parse("ok\n[z-a]\n", Path::new("/h"), Some("/c/ignore".into()));
        assert!(matches!(err, Err(Error::IgnoreInvalid { line: 2, .. })), "{err:?}");
    }

    #[test]
    fn a_link_into_a_folder_left_out_is_left_out() {
        let r = rules(".cache/\n");
        let below = |root: &str, path: &str| r.leaves_out_below(Path::new(root), Path::new(path));
        assert!(below("/home/u", "/home/u/.cache/deep/file"));
        assert!(!below("/home/u", "/home/u/src/file"));
        assert!(!below("/home/u/.cache", "/home/u/.cache/deep"), "the root was asked for");
    }

    #[test]
    fn the_built_in_rules_parse_and_leave_out_git_and_caches() {
        let r = rules(BUILT_IN);
        for folder in [".git", ".cache", "node_modules", "__pycache__"] {
            assert!(r.leaves_out(&Path::new("/home/u/p").join(folder), true), "{folder}");
        }
        for kept in [".claude", ".config", ".ssh", "cache", "target"] {
            assert!(!r.leaves_out(&Path::new("/home/u").join(kept), true), "{kept}");
        }
    }
}
