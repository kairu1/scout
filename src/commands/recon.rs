//! `scout recon`: report on the indexed ground; accept and revoke
//! exceptions; record a baseline. Reports never repair.

use std::path::{Path, PathBuf};

use super::{logging, open_default_db};
use crate::platform::time::unix_now;
use crate::recon::checks::Context;
use crate::recon::report::{Since, OWN_CHECKS};
use crate::recon::{run, store, Check, Report, Severity};
use crate::{config, index, locations, platform, Error};

/// What to report and how.
pub struct ReconArgs {
    /// One tree only.
    pub path: Option<PathBuf>,
    /// One check only.
    pub check: Option<String>,
    pub format: String,
    /// The severity that makes the exit code 1.
    pub fail_on: String,
    /// Every finding on its own line instead of a summary by kind.
    pub full: bool,
    /// Accepted findings too, which only a full listing can show.
    pub all: bool,
    /// Only findings first seen after the previous run.
    pub since_last: bool,
}

/// The report.
pub fn recon(args: ReconArgs) -> crate::Result<u8> {
    let ReconArgs { path, check, format, fail_on, full, all, since_last } = args;
    let (format, fail_on) = (format.as_str(), fail_on.as_str());
    if !matches!(format, "human" | "tsv") {
        return Err(Error::UnknownFormat { given: format.to_string(), wanted: "human|tsv" });
    }
    let Some(threshold) = Severity::parse(fail_on) else {
        return Err(Error::UnknownFormat {
            given: fail_on.to_string(),
            wanted: "low|high|critical",
        });
    };
    if let Some(name) = &check {
        if !OWN_CHECKS.iter().any(|(own, _)| own == name) {
            check_named(name)?;
        }
    }
    logging::init(logging::Sink::Stderr);
    let home = platform::xdg::home()?;
    let conn = open_default_db()?;
    let under = match &path {
        Some(p) => Some(
            std::fs::canonicalize(p).map_err(|e| Error::io(format!("recon {}", p.display()), e))?,
        ),
        None => None,
    };
    let ctx = Context { euid: platform::fs::euid(), now: unix_now(), home: &home };
    // The previous run's time, read before this run records its own.
    let previous = run::last_recon_at(&conn)?;
    let stats = run::scan(&conn, under.as_deref(), &ctx)?;
    tracing::info!(paths = stats.paths, findings = stats.findings, "recon.scan");

    let mut findings =
        store::load(&conn, under.as_deref().map(|p| p.to_str().unwrap_or_default()))?;
    if stats.paths == 0 {
        eprintln!("scout: nothing is indexed there yet: scout index PATH");
    }
    let since = if since_last {
        // Own-state findings are computed fresh and carry no first-seen
        // time, so the "new" view is about stored findings only.
        if let Some(t) = previous {
            findings.retain(|f| f.first_seen > t);
        }
        Some(Since { previous })
    } else {
        None
    };
    let (mut own_state, mut wrapper_sites) = match (&under, since_last) {
        // A narrowed run is about that tree, not about scout itself.
        (Some(_), _) | (None, true) => (Vec::new(), Vec::new()),
        (None, false) => {
            let chain = locations::discovery_chain()?;
            let config_path = config::discover(&chain)?;
            let rc_files = rc_files(&home);
            run::own_state(
                config_path.as_deref(),
                &locations::trust_store()?,
                &locations::index_db()?,
                &wrapper_candidates(&rc_files, &home),
                &rc_files,
                ctx.euid,
            )
        }
    };
    if let Some(name) = &check {
        findings.retain(|f| f.check.name() == name);
        own_state.retain(|f| f.check == name);
        wrapper_sites.clear();
    }
    let paths = stats.paths;
    let report = Report { findings, own_state, wrapper_sites, show_accepted: all, since, paths };
    match format {
        "tsv" => print!("{}", report.render_tsv()),
        _ if full || all || check.is_some() => print!("{}", report.render_full(Some(&home))),
        _ => print!("{}", report.render_summary(Some(&home))),
    }
    let code = report.exit_code(threshold);
    let _ = index::recovery::shutdown(conn);
    Ok(code)
}

/// The rc files a shell may source the wrapper from, with zsh's own when
/// `ZDOTDIR` moves it out of home.
fn rc_files(home: &Path) -> Vec<PathBuf> {
    let mut files = run::rc_files(home);
    if let Some(dir) = std::env::var_os("ZDOTDIR").filter(|d| !d.is_empty()) {
        let moved = PathBuf::from(dir).join(".zshrc");
        if !files.contains(&moved) {
            files.push(moved);
        }
    }
    files
}

/// Where the shell wrapper may live: wherever an rc file sources it from,
/// beside the running binary, in the source checkout the binary was built
/// in, where the release installer puts it (`$PREFIX/share/scout-dist`,
/// next to `$PREFIX/bin`), or under the config directory. Only files that
/// exist are checked, each once.
fn wrapper_candidates(rc_files: &[PathBuf], home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("scout.bash"));
            out.push(dir.join("../../shell/scout.bash"));
            out.push(dir.join("../share/scout-dist/scout.bash"));
        }
    }
    if let Ok(cfg) = platform::xdg::config_home() {
        out.push(cfg.join("scout/scout.bash"));
    }
    out.extend(rc_files.iter().flat_map(|rc| run::sourced_wrappers(rc, home)));
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| p.is_file() && seen.insert(std::fs::canonicalize(p).unwrap_or(p.clone())));
    out
}

fn canonical_text(path: &Path) -> crate::Result<String> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|e| Error::io(format!("recon {}", path.display()), e))?;
    canonical
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::ConfigRefused(format!("{}: path is not valid UTF-8", path.display())))
}

fn check_named(name: &str) -> crate::Result<Check> {
    Check::parse(name).ok_or_else(|| Error::UnknownFormat {
        given: name.to_string(),
        wanted: "a check name such as world-writable-dir (see `scout recon`)",
    })
}

/// `scout recon accept PATH CHECK --reason TEXT`.
pub fn accept(path: &Path, check: &str, reason: &str) -> crate::Result<u8> {
    logging::init(logging::Sink::Stderr);
    let check = check_named(check)?;
    let conn = open_default_db()?;
    let text = canonical_text(path)?;
    let outcome = store::accept(&conn, &text, check, reason, unix_now())?;
    let _ = index::recovery::shutdown(conn);
    match outcome {
        store::Accepted::Recorded => {
            println!("accepted {} on {text}", check.name());
            Ok(0)
        }
        store::Accepted::NoSuchFinding => {
            eprintln!(
                "scout: no {} finding on {text}; run `scout recon` first (accepting a finding that \
                 does not exist is not a decision)",
                check.name()
            );
            Ok(1)
        }
    }
}

/// `scout recon revoke PATH CHECK`.
pub fn revoke(path: &Path, check: &str) -> crate::Result<u8> {
    logging::init(logging::Sink::Stderr);
    let check = check_named(check)?;
    let conn = open_default_db()?;
    let text = canonical_text(path)?;
    let removed = store::revoke(&conn, &text, check)?;
    let _ = index::recovery::shutdown(conn);
    if removed {
        println!("revoked {} on {text}", check.name());
        Ok(0)
    } else {
        eprintln!("scout: no exception for {} on {text}", check.name());
        Ok(1)
    }
}

/// `scout recon baseline PATH`: record the project's entry points.
pub fn baseline(path: &Path) -> crate::Result<u8> {
    logging::init(logging::Sink::Stderr);
    let conn = open_default_db()?;
    let text = canonical_text(path)?;
    let row: Option<i64> = conn
        .query_row(
            "SELECT rowid FROM paths WHERE path = :p AND tombstoned_at IS NULL",
            rusqlite::named_params! { ":p": text },
            |r| r.get(0),
        )
        .ok();
    let Some(path_id) = row else {
        eprintln!("scout: {text} is not in the index; run `scout index` over it first");
        let _ = index::recovery::shutdown(conn);
        return Ok(1);
    };
    let count = store::record_baseline(&conn, path_id, Path::new(&text), unix_now())?;
    let _ = index::recovery::shutdown(conn);
    println!("recorded {count} entry point(s) for {text}");
    Ok(0)
}
