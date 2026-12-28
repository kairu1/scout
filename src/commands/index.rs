//! `scout index [PATH]`: walk a tree into the index, or every known tree
//! again. A path inside a known root re-walks that root the way it was
//! walked before unless a flag says otherwise; a new path is a new root;
//! a path that would contain a root is refused. `--forget PATH` drops a
//! root, keeping its rows' history for a while.
//!
//! Owns: resolving a path to a root, walking one or every root, the
//! per-root report line, forgetting. Refuses to know about: rows,
//! ranking, the picker. Exposes: `index`, `walk_root`, `walk_known_root`,
//! `walk_all`, `WalkRequest`.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};

use rusqlite::Connection;

use super::{logging, open_default_db};
use crate::index::ignored::IgnoreRules;
use crate::index::roots::{self, Root, WalkFlags};
use crate::index::walk::{walk, WalkConfig};
use crate::index::write::{
    batched_insert_with, InsertStats, MultiWalk, WriteOptions, DEFAULT_BATCH_SIZE, PURGE_AFTER_SECS,
};
use crate::platform::time::unix_now;
use crate::platform::{signals, xdg};
use crate::ui::strip;
use crate::words::{counted, thousands, tilde};
use crate::{index, locations, search, Error};

/// What `scout index` was asked to do with one path.
pub struct WalkRequest {
    pub path: PathBuf,
    pub flags: WalkFlags,
    pub progress: Option<Arc<AtomicU64>>,
}

/// Walk one root on `conn`: resolve the path to its root (creating one),
/// store the flags, walk with them. The path is canonicalised first so
/// the root records exactly the tree walked.
pub fn walk_root(
    conn: &mut Connection,
    request: &WalkRequest,
) -> crate::Result<(Root, InsertStats)> {
    // A root is a directory that exists, by its canonical name: a typo
    // or a relative path must not become a tree scout walks forever.
    let canonical = std::fs::canonicalize(&request.path)
        .map_err(|e| Error::io(format!("index {}", request.path.display()), e))?;
    if !canonical.is_dir() {
        return Err(Error::io(
            format!("index {}", request.path.display()),
            std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a directory"),
        ));
    }
    // Read before the root is recorded: a mistake in the ignore file must
    // not leave a tree behind that was never walked.
    let rules = ignore_rules()?;
    let root = roots::ensure(conn, &canonical, request.flags)?;
    let stats = walk_known_root(conn, &root, rules, request.progress.clone())?;
    Ok((root, stats))
}

/// Walk a root exactly as its stored flags say.
pub fn walk_known_root(
    conn: &mut Connection,
    root: &Root,
    ignore: IgnoreRules,
    progress: Option<Arc<AtomicU64>>,
) -> crate::Result<InsertStats> {
    // A root whose directory is gone (unmounted, deleted) is not an empty
    // tree: walking it would tombstone every row. Report it and leave
    // the previous generation serving.
    if !root.path.is_dir() {
        return Ok(InsertStats { absent: true, ..InsertStats::default() });
    }
    let config = WalkConfig {
        root: root.path.clone(),
        follow_symlinks: root.follow,
        hidden: root.hidden,
        ignore,
    };
    let options =
        WriteOptions { batch_size: DEFAULT_BATCH_SIZE, root, recon: root.recon, progress };
    batched_insert_with(conn, walk(&config), &options)
        .map_err(|err| Error::io("index run failed", std::io::Error::other(err.to_string())))
}

/// Walk every root again, each the way it was walked before, in the
/// order they were added. Stops after a cancelled walk; roots already
/// completed stay completed. `label` receives "root (i of n)" as each
/// walk starts, for a live display.
pub fn walk_all(
    conn: &mut Connection,
    progress: Option<Arc<AtomicU64>>,
    label: Option<Arc<RwLock<String>>>,
) -> crate::Result<MultiWalk> {
    let roots = roots::list(conn)?;
    if roots.is_empty() {
        return Err(Error::NoRoots);
    }
    let rules = ignore_rules()?;
    let mut report = MultiWalk { walks: Vec::new(), roots_total: roots.len() };
    for (i, root) in roots.iter().enumerate() {
        if let Some(label) = &label {
            if let Ok(mut l) = label.write() {
                *l = format!("{} ({} of {})", root.path.display(), i + 1, roots.len());
            }
        }
        if let Some(progress) = &progress {
            progress.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        let stats = walk_known_root(conn, root, rules.clone(), progress.clone())?;
        let completed = stats.completed;
        report.walks.push((root.path.clone(), stats));
        if !completed || signals::interrupt_requested() {
            break;
        }
    }
    Ok(report)
}

fn ignore_rules() -> crate::Result<IgnoreRules> {
    IgnoreRules::load(&locations::ignore_chain()?, &xdg::home()?)
}

/// What a person wants to know after a walk: how much can be found now, and
/// whether something there needs a look.
fn report_line(conn: &Connection, root: &Path, stats: &InsertStats) -> crate::Result<String> {
    let home = xdg::home()?;
    let name = strip::clean(&tilde(root, Some(&home)));
    if stats.absent {
        return Ok(format!("{name}: NOT PRESENT, the folder is missing; its last index is kept"));
    }
    if !stats.completed {
        return Ok(format!("{name}: INCOMPLETE, stopped before the end; its last index is kept"));
    }
    let (paths, serious) = search::root_counts(conn, root)?;
    let mut line = format!("indexed {name}: {}", counted(paths, "path", "paths"));
    let unread = (stats.skipped + stats.errors) as usize;
    if unread > 0 {
        line.push_str(&format!(", {} left out", thousands(unread)));
    }
    if serious > 0 {
        let needs = if serious == 1 { "needs" } else { "need" };
        let paths = counted(serious, "path", "paths");
        line.push_str(&format!("\n  {paths} {needs} attention: scout recon"));
    }
    Ok(line)
}

/// Walking a home folder takes a moment; say so to someone watching.
fn announce(root: &Path) {
    if std::io::stderr().is_terminal() {
        eprintln!("indexing {} ...", strip::clean(&root.display().to_string()));
    }
}

/// `scout index` with its arguments already reduced to intent.
pub fn index(path: Option<PathBuf>, flags: WalkFlags, forget: bool) -> crate::Result<u8> {
    logging::init(logging::Sink::Stderr);
    signals::install().map_err(Error::Signals)?;
    let mut conn = open_default_db()?;
    let code = match (path, forget) {
        (Some(path), true) => {
            // A forgotten tree may be gone from disk: fall back to the
            // path as typed, minus a trailing slash, against the stored
            // canonical text.
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| {
                let text = path.display().to_string();
                let trimmed = text.trim_end_matches('/');
                PathBuf::from(if trimmed.is_empty() { "/" } else { trimmed })
            });
            match roots::forget(&conn, &canonical, unix_now())? {
                Some(rows) => {
                    println!(
                        "forgot {}: {} no longer found; the files are untouched, and their \
                         history is kept for {} days in case you index them again",
                        strip::clean(&tilde(&canonical, Some(&xdg::home()?))),
                        counted(rows as usize, "path is", "paths are"),
                        PURGE_AFTER_SECS / 86_400
                    );
                    0
                }
                None => {
                    eprintln!(
                        "scout: {} is not an indexed tree; `scout doctor` lists them",
                        canonical.display()
                    );
                    1
                }
            }
        }
        (None, true) => {
            return Err(Error::UnknownFormat {
                given: "--forget".into(),
                wanted: "a path: scout index --forget <path>",
            })
        }
        (Some(path), false) => {
            announce(&path);
            let request = WalkRequest { path, flags, progress: None };
            let (root, stats) = walk_root(&mut conn, &request)?;
            println!("{}", report_line(&conn, &root.path, &stats)?);
            u8::from(!stats.completed)
        }
        (None, false) => {
            announce(Path::new("every tree"));
            let report = walk_all(&mut conn, None, None)?;
            for (path, stats) in &report.walks {
                println!("{}", report_line(&conn, path, stats)?);
            }
            u8::from(!report.all_completed())
        }
    };
    index::recovery::shutdown(conn)
        .map_err(|err| Error::io("shutdown", std::io::Error::other(err.to_string())))?;
    Ok(code)
}
