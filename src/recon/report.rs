//! The recon report: a summary by kind of finding, every finding in a
//! human layout, and TSV with the two unconstrained fields last.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::checks::Severity;
use super::run::WrapperSite;
use super::store::StoredFinding;
use crate::ui::strip::clean;
use crate::words::{counted, thousands, tilde};

/// Findings on scout's own files (config, trust store, index, wrapper),
/// which are not index rows and are computed fresh on every run.
#[derive(Debug, Clone)]
pub struct OwnStateFinding {
    pub check: &'static str,
    pub severity: Severity,
    pub path: String,
    pub detail: String,
}

/// What a finding on one of scout's own files means, by check name.
pub const OWN_CHECKS: [(&str, &str); 3] = [
    ("own-config-exposed", "others can edit the config that says what scout runs"),
    ("own-state-mode", "others can read or change what scout stores"),
    ("own-wrapper-writable", "others can edit a file your shell loads"),
];

/// The `--since-last` view: findings first seen after the previous run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since {
    /// When the previous run happened; `None` on the first run, when
    /// everything is new.
    pub previous: Option<i64>,
}

pub struct Report {
    pub findings: Vec<StoredFinding>,
    pub own_state: Vec<OwnStateFinding>,
    /// Where the shell wrapper was found.
    pub wrapper_sites: Vec<WrapperSite>,
    /// Show accepted findings too.
    pub show_accepted: bool,
    /// Set when the findings were narrowed to what is new.
    pub since: Option<Since>,
    /// How many paths this run looked at.
    pub paths: usize,
}

/// Paths named per kind of finding in the summary.
const EXAMPLES: usize = 5;
/// Columns of a finding's detail the summary shows.
const DETAIL_COLS: usize = 60;

/// Every finding of one check at one severity.
struct Kind<'a> {
    severity: Severity,
    check: &'a str,
    meaning: &'a str,
    fix: Option<&'a str>,
    /// Path and detail.
    found: Vec<(&'a str, &'a str)>,
}

impl Report {
    /// Highest unaccepted severity, or `None` when the ground is clean.
    pub fn worst(&self) -> Option<Severity> {
        self.findings
            .iter()
            .filter(|f| f.accepted.is_none())
            .map(|f| f.severity)
            .chain(self.own_state.iter().map(|f| f.severity))
            .max()
    }

    /// 0 when nothing at or above `threshold` is unaccepted, else 1.
    pub fn exit_code(&self, threshold: Severity) -> u8 {
        match self.worst() {
            Some(worst) if worst >= threshold => 1,
            _ => 0,
        }
    }

    /// The unaccepted findings by kind, worst first, then the larger kind.
    fn kinds(&self) -> Vec<Kind<'_>> {
        let own = self.own_state.iter().map(|f| {
            let meaning = OWN_CHECKS.iter().find(|(name, _)| *name == f.check);
            (f.severity, f.check, meaning.map_or("", |(_, m)| m), None, (&*f.path, &*f.detail))
        });
        let indexed = self.findings.iter().filter(|f| f.accepted.is_none()).map(|f| {
            let (name, meaning, fix) = (f.check.name(), f.check.meaning(), f.check.fix());
            (f.severity, name, meaning, fix, (&*f.path, &*f.detail))
        });
        let mut kinds: Vec<Kind<'_>> = Vec::new();
        for (severity, check, meaning, fix, found) in own.chain(indexed) {
            match kinds.iter_mut().find(|k| k.severity == severity && k.check == check) {
                Some(kind) => kind.found.push(found),
                None => kinds.push(Kind { severity, check, meaning, fix, found: vec![found] }),
            }
        }
        kinds.sort_by_key(|k| (std::cmp::Reverse(k.severity), std::cmp::Reverse(k.found.len())));
        kinds
    }

    /// The answer first: how much to fix, how much is minor. Then one entry
    /// per kind of finding, with a few of its paths and the way out. A low
    /// kind is a line, however many paths it holds.
    pub fn render_summary(&self, home: Option<&Path>) -> String {
        let kinds = self.kinds();
        let total = |serious: bool| -> usize {
            let wanted = kinds.iter().filter(|k| (k.severity >= Severity::High) == serious);
            wanted.map(|k| k.found.len()).sum()
        };
        let (serious, minor) = (total(true), total(false));
        let mut out = match self.since {
            Some(Since { previous: Some(t) }) if kinds.is_empty() => {
                format!("nothing new since {}\n", iso_date(t))
            }
            Some(Since { previous: Some(t) }) => {
                format!("{} new since {}\n", thousands(serious + minor), iso_date(t))
            }
            Some(Since { previous: None }) if !kinds.is_empty() => {
                format!("{} new (first run)\n", thousands(serious + minor))
            }
            Some(Since { previous: None }) => "no findings (first run)\n".to_string(),
            None if kinds.is_empty() => {
                format!("no findings in {}\n", counted(self.paths, "path", "paths"))
            }
            None => format!(
                "{} to fix, {} minor, in {}\n",
                thousands(serious),
                thousands(minor),
                counted(self.paths, "path", "paths")
            ),
        };
        let mut severity = None;
        for kind in &kinds {
            if severity != Some(kind.severity) {
                severity = Some(kind.severity);
                out.push_str(&format!("\n{}\n", kind.severity.as_str()));
            }
            out.push_str(&kind.entry(home));
        }
        if !kinds.is_empty() {
            out.push_str("\nevery path: scout recon --full, or --check NAME for one kind\n");
        }
        if serious > 0 {
            out.push_str("meant to be so: scout recon accept PATH NAME --reason TEXT\n");
        }
        let accepted = self.findings.iter().filter(|f| f.accepted.is_some()).count();
        if accepted > 0 {
            out.push_str(&format!("{} accepted, hidden; --all shows them\n", thousands(accepted)));
        }
        out
    }

    /// Every finding on its own line, grouped by severity, critical first;
    /// the last line says how many accepted findings are hidden.
    pub fn render_full(&self, home: Option<&Path>) -> String {
        let show = |s: &str| clean(s);
        let tilde = |p: &str| tilde(Path::new(p), home);
        let mut out = String::new();
        if let Some(since) = self.since {
            let new = self.findings.iter().filter(|f| f.accepted.is_none()).count();
            out.push_str(&match since.previous {
                Some(t) => format!("{new} new since {}\n", iso_date(t)),
                None => format!("{new} new (first run)\n"),
            });
        }
        let mut counts = [0usize; 4];
        let mut hidden = 0usize;
        for severity in [Severity::Critical, Severity::High, Severity::Low] {
            let mut section = String::new();
            for f in &self.own_state {
                if f.severity == severity {
                    section.push_str(&format!(
                        "  {:<21} {}  {}\n",
                        f.check,
                        show(&tilde(&f.path)),
                        show(&f.detail)
                    ));
                }
            }
            for f in &self.findings {
                if f.severity != severity {
                    continue;
                }
                if let Some(reason) = &f.accepted {
                    if !self.show_accepted {
                        hidden += 1;
                        continue;
                    }
                    section.push_str(&format!(
                        "  {:<21} {}  {} (accepted: {})\n",
                        f.check.name(),
                        show(&tilde(&f.path)),
                        show(&f.detail),
                        show(reason)
                    ));
                    continue;
                }
                counts[severity as usize] += 1;
                section.push_str(&format!(
                    "  {:<21} {}  {}\n",
                    f.check.name(),
                    show(&tilde(&f.path)),
                    show(&f.detail)
                ));
            }
            if !section.is_empty() {
                out.push_str(&format!("\n{}\n", severity.as_str()));
                out.push_str(&section);
            }
        }
        let own = self.own_state.len();
        out.push_str(&format!(
            "\n{} critical, {} high, {} low{}{}\n",
            counts[Severity::Critical as usize]
                + self.own_state.iter().filter(|f| f.severity == Severity::Critical).count(),
            counts[Severity::High as usize]
                + self.own_state.iter().filter(|f| f.severity == Severity::High).count(),
            counts[Severity::Low as usize]
                + self.own_state.iter().filter(|f| f.severity == Severity::Low).count(),
            if hidden > 0 {
                format!(" ({hidden} accepted, hidden; --all shows them)")
            } else {
                String::new()
            },
            if own > 0 { format!("; {own} on scout's own files") } else { String::new() },
        ));
        if self.findings.is_empty() && self.own_state.is_empty() {
            out = match self.since {
                Some(Since { previous: Some(t) }) => format!("nothing new since {}\n", iso_date(t)),
                Some(Since { previous: None }) => "no findings (first run)\n".to_string(),
                None => "no findings\n".to_string(),
            };
        }
        for site in &self.wrapper_sites {
            out.push_str(&match site.line {
                Some(line) => format!(
                    "wrapper: {} line {line}\n",
                    show(&tilde(&site.path.display().to_string()))
                ),
                None => format!("wrapper: {}\n", show(&tilde(&site.path.display().to_string()))),
            });
        }
        out
    }

    /// `severity check first_seen last_seen accepted path detail`, one per
    /// line. `detail` is last because scout builds it from a path; `path`
    /// is second to last because it is the other unconstrained field and
    /// `detail` never contains a tab. Own-state rows carry `0 0` for the
    /// two timestamps and `-` for accepted.
    pub fn render_tsv(&self) -> String {
        let fold = |s: &str| s.replace(['\t', '\n'], " ");
        let mut out = String::new();
        for f in &self.own_state {
            out.push_str(&format!(
                "{}\t{}\t0\t0\t-\t{}\t{}\n",
                f.severity.as_str(),
                f.check,
                fold(&f.path),
                fold(&f.detail)
            ));
        }
        for f in &self.findings {
            if f.accepted.is_some() && !self.show_accepted {
                continue;
            }
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                f.severity.as_str(),
                f.check.name(),
                f.first_seen,
                f.last_seen,
                if f.accepted.is_some() { "accepted" } else { "-" },
                fold(&f.path),
                fold(&f.detail)
            ));
        }
        out
    }
}

impl Kind<'_> {
    fn entry(&self, home: Option<&Path>) -> String {
        let count = thousands(self.found.len());
        if self.severity < Severity::High {
            let place = mostly_under(self.found.iter().map(|(path, _)| *path), home)
                .map(|place| format!(", {}", clean(&place)))
                .unwrap_or_default();
            return format!("  {} ({count}): {}{place}\n", self.check, self.meaning);
        }
        let mut out = format!("  {} ({count}): {}\n", self.check, self.meaning);
        for (path, detail) in self.found.iter().take(EXAMPLES) {
            // The heading said "credential file"; here only the mode is news.
            let detail = clean(match detail.find("file, mode ") {
                Some(at) => &detail[at + "file, ".len()..],
                None => detail,
            });
            let mut shown: String = detail.chars().take(DETAIL_COLS).collect();
            if shown.len() < detail.len() {
                shown.push_str("..");
            }
            out.push_str(&format!("    {}  {shown}\n", clean(&tilde(Path::new(path), home))));
        }
        if self.found.len() > EXAMPLES {
            out.push_str(&format!("    and {} more\n", thousands(self.found.len() - EXAMPLES)));
        }
        if let Some(fix) = self.fix {
            out.push_str(&format!("    fix: {fix}\n"));
        }
        out
    }
}

/// The deepest folder that holds at least four fifths of `paths`, when it
/// says more than "your home folder" or "the disk".
fn mostly_under<'a>(
    paths: impl Iterator<Item = &'a str> + Clone,
    home: Option<&Path>,
) -> Option<String> {
    let total = paths.clone().count();
    let mut folder = PathBuf::from("/");
    let mut held = total;
    loop {
        let mut children: HashMap<&std::ffi::OsStr, usize> = HashMap::new();
        for path in paths.clone() {
            if let Ok(rest) = Path::new(path).strip_prefix(&folder) {
                if let Some(child) = rest.components().next() {
                    *children.entry(child.as_os_str()).or_default() += 1;
                }
            }
        }
        // Two children cannot both hold four fifths, so this is one answer.
        match children.into_iter().find(|(_, n)| n * 5 >= total * 4) {
            Some((child, n)) => {
                folder.push(child);
                held = n;
            }
            None => break,
        }
    }
    if total < 2 || folder == Path::new("/") || Some(&*folder) == home {
        let only = paths.clone().next().filter(|_| total == 1)?;
        return Some(tilde(Path::new(only), home));
    }
    let how = if held == total { "all" } else { "mostly" };
    Some(format!("{how} in {}", tilde(&folder, home)))
}

/// A unix timestamp as an ISO-8601 date-time, for the human report.
fn iso_date(t: i64) -> String {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.max(0) as u64);
    crate::platform::time::iso8601(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::checks::Check;

    fn stored(
        check: Check,
        severity: Severity,
        path: &str,
        accepted: Option<&str>,
    ) -> StoredFinding {
        StoredFinding {
            path_id: 1,
            path: path.to_string(),
            check,
            severity,
            detail: "d".into(),
            fact: "f".into(),
            first_seen: 1,
            last_seen: 2,
            accepted: accepted.map(str::to_string),
        }
    }

    #[test]
    fn exit_code_keys_off_the_threshold_and_ignores_accepted() {
        let report = Report {
            findings: vec![
                stored(Check::GroupWritable, Severity::Low, "/a", None),
                stored(Check::Suid, Severity::Critical, "/b", Some("known")),
            ],
            own_state: vec![],
            wrapper_sites: vec![],
            show_accepted: false,
            since: None,
            paths: 9,
        };
        assert_eq!(report.worst(), Some(Severity::Low));
        assert_eq!(report.exit_code(Severity::High), 0, "an accepted critical does not fail");
        assert_eq!(report.exit_code(Severity::Low), 1);
        let clean = Report {
            findings: vec![],
            own_state: vec![],
            wrapper_sites: vec![],
            show_accepted: false,
            since: None,
            paths: 9,
        };
        assert_eq!(clean.exit_code(Severity::Low), 0);
        assert!(clean.render_summary(None).contains("no findings"));
    }

    /// `--since-last` heads the report with how many are new and since
    /// when; a clean view says so; the first run says it is the first.
    #[test]
    fn since_last_heads_the_report_with_the_count_and_the_previous_run() {
        let report = Report {
            findings: vec![stored(Check::Suid, Severity::Critical, "/b", None)],
            own_state: vec![],
            wrapper_sites: vec![],
            show_accepted: false,
            since: Some(Since { previous: Some(1_700_000_000) }),
            paths: 9,
        };
        let full = report.render_full(None);
        assert!(full.starts_with("1 new since 2023-11-14T22:13:20Z\n"), "{full}");
        let text = report.render_summary(None);
        assert!(text.starts_with("1 new since 2023-11-14T22:13:20Z\n"), "{text}");
        let clean = Report { findings: vec![], ..report };
        assert!(
            clean.render_summary(None).starts_with("nothing new since 2023"),
            "{}",
            clean.render_summary(None)
        );
        let first = Report { since: Some(Since { previous: None }), ..clean };
        assert!(first.render_summary(None).starts_with("no findings (first run)"));
    }

    /// The wrapper's location closes the human report and never enters
    /// the TSV, which lists findings only.
    #[test]
    fn the_wrapper_site_is_reported_with_its_line_and_kept_out_of_tsv() {
        let report = Report {
            findings: vec![],
            own_state: vec![],
            wrapper_sites: vec![WrapperSite { path: "/home/u/.bashrc".into(), line: Some(42) }],
            show_accepted: false,
            since: None,
            paths: 9,
        };
        assert!(report
            .render_full(Some(Path::new("/home/u")))
            .ends_with("wrapper: ~/.bashrc line 42\n"));
        assert_eq!(report.render_tsv(), "");
    }

    #[test]
    fn human_render_groups_by_severity_and_hides_accepted_unless_asked() {
        let mut report = Report {
            findings: vec![
                stored(Check::GroupWritable, Severity::Low, "/home/u/a", None),
                stored(Check::WorldWritableDir, Severity::Critical, "/home/u/b", None),
                stored(Check::Suid, Severity::Critical, "/home/u/c", Some("ok")),
            ],
            own_state: vec![],
            wrapper_sites: vec![],
            show_accepted: false,
            since: None,
            paths: 9,
        };
        let text = report.render_full(Some(Path::new("/home/u")));
        let crit = text.find("\ncritical\n").unwrap();
        let low = text.find("\nlow\n").unwrap();
        assert!(crit < low, "critical before low:\n{text}");
        assert!(text.contains("~/b"), "home collapsed:\n{text}");
        assert!(!text.contains("~/c"), "accepted hidden by default:\n{text}");
        assert!(text.contains("1 accepted, hidden"), "{text}");
        report.show_accepted = true;
        assert!(report.render_full(Some(Path::new("/home/u"))).contains("(accepted: ok)"));
    }

    /// Thousands of paths with the same minor fact are one line that says
    /// where they are; a serious kind names a few and the way to fix it.
    #[test]
    fn the_summary_groups_by_kind_and_stays_short() {
        let many = |check, severity, folder: &str, n: usize| {
            let one = move |i| stored(check, severity, &format!("{folder}/f{i:04}"), None);
            (0..n).map(one).collect::<Vec<_>>()
        };
        let mut findings = many(Check::GroupWritable, Severity::Low, "/home/u/.env/lib", 1990);
        findings.extend(many(Check::GroupWritable, Severity::Low, "/home/u/other", 10));
        findings.extend(many(Check::SecretExposed, Severity::Critical, "/home/u/p", 12));
        findings.push(stored(Check::Suid, Severity::Critical, "/home/u/c", Some("known")));
        let own = OwnStateFinding {
            check: OWN_CHECKS[1].0,
            severity: Severity::High,
            path: "/home/u/index.db".into(),
            detail: "mode 644".into(),
        };
        let report = Report {
            findings,
            own_state: vec![own],
            wrapper_sites: vec![],
            show_accepted: false,
            since: None,
            paths: 5000,
        };
        let text = report.render_summary(Some(Path::new("/home/u")));
        assert!(text.starts_with("13 to fix, 2,000 minor, in 5,000 paths\n"), "{text}");
        assert!(text.contains("group-writable (2,000)"), "{text}");
        assert!(text.contains("mostly in ~/.env/lib\n"), "{text}");
        assert!(text.contains("~/p/f0004  d\n    and 7 more\n    fix: chmod 600"), "{text}");
        assert!(text.contains("~/index.db  mode 644"), "{text}");
        assert!(text.contains("1 accepted, hidden") && !text.contains("suid"), "{text}");
        assert!(text.lines().count() < 25, "{text}");
    }

    #[test]
    fn a_folder_is_named_only_when_it_says_something() {
        let place =
            |paths: &[&str]| mostly_under(paths.iter().copied(), Some(Path::new("/home/u")));
        assert_eq!(place(&["/home/u/a/x", "/home/u/a/y"]).as_deref(), Some("all in ~/a"));
        assert_eq!(place(&["/home/u/a/x", "/home/u/b/y"]), None, "only the home folder");
        assert_eq!(place(&["/srv/x", "/opt/y"]), None);
        assert_eq!(place(&["/home/u/a/x"]).as_deref(), Some("~/a/x"), "one path is itself");
        // The folder can be a finding itself.
        assert_eq!(place(&["/home/u/a", "/home/u/a/y"]).as_deref(), Some("all in ~/a"));
    }

    #[test]
    fn tsv_puts_path_then_detail_last_and_folds_tabs() {
        let mut f = stored(Check::WorldWritableFile, Severity::High, "/x/we\tird", None);
        f.detail = "line\nbreak".into();
        let report = Report {
            findings: vec![f],
            own_state: vec![],
            wrapper_sites: vec![],
            show_accepted: false,
            since: None,
            paths: 9,
        };
        let line = report.render_tsv();
        let fields: Vec<&str> = line.trim_end().splitn(7, '\t').collect();
        assert_eq!(fields[0], "high");
        assert_eq!(fields[1], "world-writable-file");
        assert_eq!(fields[4], "-");
        assert_eq!(fields[5], "/x/we ird", "a tab in the path is folded");
        assert_eq!(fields[6], "line break");
    }
}
