//! `scout doctor`: a read-only snapshot of the state scout resolves at
//! startup. Which config won discovery, whether it is trusted, what the
//! index holds, how the environment reads.
//!
//! Owns: the report model (`Report`, `Section`, `Check`, `Level`) and its
//! three renderings: the summary, everything, and TSV.
//! Refuses to: prompt, create, migrate, re-trust, repair, or open the
//! index through the normal open path (which does all of those). It
//! prints a closed allowlist of environment variables, never the
//! environment, because this output exists to be pasted into bug reports.
//! Exposes: `report()`.

mod checks;

use crate::words::counted;

pub use checks::ENV_ALLOWLIST;

/// What the summary shows even when it is ok: section, check, and the word
/// a person knows it by.
const HEADLINES: [(&str, &str, &str); 5] = [
    ("config", "resolved", "config"),
    ("config", "load", "actions"),
    ("config", "ignore", "ignore"),
    ("index", "paths", "paths"),
    ("index", "roots", "trees"),
];

/// Severity of one check. Only `Fail` affects the exit code: a missing
/// index is the correct state on a fresh machine, not a broken one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    pub fn as_str(&self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        }
    }
}

#[derive(Debug)]
pub struct Check {
    pub name: String,
    pub level: Level,
    pub detail: String,
}

impl Check {
    /// Details carry config paths, environment values and log lines, all
    /// of them attacker-influenceable and all of them printed to a
    /// terminal. Stripping here covers every construction site rather
    /// than asking each one to remember.
    pub(crate) fn new(name: &str, level: Level, detail: impl Into<String>) -> Check {
        Check { name: name.to_string(), level, detail: crate::ui::strip::clean(&detail.into()) }
    }
}

#[derive(Debug)]
pub struct Section {
    pub title: &'static str,
    pub checks: Vec<Check>,
}

#[derive(Debug)]
pub struct Report {
    pub sections: Vec<Section>,
}

impl Report {
    /// Worst severity anywhere in the report.
    pub fn worst(&self) -> Level {
        self.sections
            .iter()
            .flat_map(|s| s.checks.iter())
            .map(|c| c.level)
            .max()
            .unwrap_or(Level::Ok)
    }

    /// 0 when nothing failed, 1 when something did. Warnings do not fail.
    pub fn exit_code(&self) -> u8 {
        if self.worst() == Level::Fail {
            1
        } else {
            0
        }
    }

    /// Tab-separated, one check per line: level, section, name, detail.
    /// Detail last, because it is the only unconstrained field.
    pub fn render_tsv(&self) -> String {
        let mut out = String::new();
        for section in &self.sections {
            for check in &section.checks {
                out.push_str(&format!(
                    "{}\t{}\t{}\t{}\n",
                    check.level.as_str(),
                    section.title,
                    check.name,
                    check.detail.replace(['\t', '\n'], " ")
                ));
            }
        }
        out
    }

    /// The verdict, the facts asked about most, and whatever is not ok.
    pub fn render_summary(&self) -> String {
        let count = |level| self.checks().filter(|(_, c)| c.level == level).count();
        let (broken, odd) = (count(Level::Fail), count(Level::Warn));
        let things = |n| counted(n, "thing", "things");
        let verdict = match (broken, odd) {
            (0, 0) => "all good".to_string(),
            (0, _) => format!("works, {} to look at", things(odd)),
            (_, 0) => format!("{} to fix", things(broken)),
            _ => format!("{} to fix, {odd} more to look at", things(broken)),
        };
        let mut out = format!("scout {}: {verdict}\n\n", env!("CARGO_PKG_VERSION"));
        for (title, check) in self.checks() {
            let headline = HEADLINES.iter().find(|(t, name, _)| *t == title && *name == check.name);
            if headline.is_none() && check.level == Level::Ok {
                continue;
            }
            let label = headline.map_or(check.name.as_str(), |(_, _, label)| label);
            out.push_str(&format!("  {:<5} {label:<10} {}\n", check.level.as_str(), check.detail));
        }
        out.push_str("\neverything it checked: scout doctor --full\n");
        out
    }

    fn checks(&self) -> impl Iterator<Item = (&'static str, &Check)> {
        self.sections.iter().flat_map(|s| s.checks.iter().map(move |c| (s.title, c)))
    }

    pub fn render(&self) -> String {
        let width = self
            .sections
            .iter()
            .flat_map(|s| s.checks.iter())
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for section in &self.sections {
            out.push_str(&format!("\n{}\n", section.title));
            for check in &section.checks {
                out.push_str(&format!(
                    "  {:<5} {:<width$}  {}\n",
                    check.level.as_str(),
                    check.name,
                    check.detail,
                    width = width
                ));
            }
        }
        out
    }
}

/// Gather the full report. Read-only: nothing here prompts, writes, or
/// mutates state.
pub fn report() -> Report {
    let home = crate::platform::xdg::home().ok();
    let home = home.as_deref();
    Report {
        sections: vec![
            checks::config_section(home),
            checks::trust_section(home),
            checks::index_section(home),
            checks::environment_section(home),
            checks::logs_section(home),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_fails_only_on_fail() {
        let mk = |level| Report {
            sections: vec![Section { title: "t", checks: vec![Check::new("c", level, "d")] }],
        };
        // A fresh machine with no index is full of warnings and is not
        // broken; only Fail may set a non-zero exit code.
        assert_eq!(mk(Level::Ok).exit_code(), 0);
        assert_eq!(mk(Level::Warn).exit_code(), 0);
        assert_eq!(mk(Level::Fail).exit_code(), 1);
    }

    #[test]
    fn worst_wins_across_sections() {
        let report = Report {
            sections: vec![
                Section { title: "a", checks: vec![Check::new("x", Level::Ok, "")] },
                Section { title: "b", checks: vec![Check::new("y", Level::Fail, "")] },
                Section { title: "c", checks: vec![Check::new("z", Level::Warn, "")] },
            ],
        };
        assert_eq!(report.worst(), Level::Fail);
        assert_eq!(report.exit_code(), 1);
    }

    /// Ok is only worth a line where people look for it; anything else
    /// always is. A headline that no check carries would go unseen.
    #[test]
    fn the_summary_shows_headlines_and_whatever_is_not_ok() {
        let report = Report {
            sections: vec![Section {
                title: "index",
                checks: vec![
                    Check::new("paths", Level::Ok, "3 live"),
                    Check::new("journal", Level::Ok, "wal"),
                    Check::new("integrity", Level::Fail, "malformed"),
                ],
            }],
        };
        let text = report.render_summary();
        assert!(text.contains("1 thing to fix"), "{text}");
        assert!(text.contains("3 live") && text.contains("FAIL  integrity"), "{text}");
        assert!(!text.contains("journal"), "{text}");
    }

    #[test]
    fn render_marks_every_level_and_indents() {
        let report = Report {
            sections: vec![Section {
                title: "index",
                checks: vec![
                    Check::new("database", Level::Ok, "~/x/index.db"),
                    Check::new("state", Level::Warn, "no index yet"),
                    Check::new("integrity", Level::Fail, "malformed"),
                ],
            }],
        };
        let text = report.render();
        assert!(text.contains("index\n"));
        assert!(text.contains("  ok    database"));
        assert!(text.contains("  warn  state"));
        assert!(text.contains("  FAIL  integrity"));
    }
}
