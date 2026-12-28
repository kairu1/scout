//! The binary: parse arguments, dispatch to `scout::commands`, turn an
//! error into one stderr line and an exit code. Nothing else lives here.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "scout",
    about = "Find a project or file, and do something with it",
    after_help = "Getting started:\n  scout index ~/projects   make a folder searchable\n  \
                  scout                    open the picker, type, press Enter\n  \
                  scout doctor             when something seems wrong\n\n\
                  'scout COMMAND --help' says more about each command.",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    /// Stay in the picker after an action.
    ///
    /// Actions that print a command for your shell still end the session,
    /// and are marked in the picker. `[scout] session = true` sets this by
    /// default.
    #[arg(short = 's', long)]
    session: bool,
    /// Write printed commands to FILE, for the shell function.
    ///
    /// The shell function passes a temporary file so that programs started
    /// from the picker keep stdout.
    #[arg(long, value_name = "FILE")]
    print_to: Option<PathBuf>,
    /// Run this session without tmux.
    ///
    /// The same as `[scout] tmux = "never"`, for one run.
    #[arg(long)]
    no_tmux: bool,
    /// The picker was started by scout's own tmux launch; on exit,
    /// detach the client instead of just ending. Not meant to be typed.
    #[arg(long, hide = true)]
    tmux_owned: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Make a folder searchable, or refresh what is indexed.
    ///
    /// With a folder, adds it, or walks it again if it is known. Without
    /// one, walks every indexed tree again the way it was walked before.
    /// What git ignores and what your ignore file names stay out. A folder
    /// that contains an indexed tree is refused.
    Index {
        /// The folder.
        path: Option<PathBuf>,
        /// Include hidden files; remembered for this tree.
        #[arg(long, overrides_with = "no_hidden", requires = "path")]
        hidden: bool,
        /// Leave hidden files out again.
        #[arg(long, overrides_with = "hidden", requires = "path")]
        no_hidden: bool,
        /// Go through symlinks; remembered for this tree.
        #[arg(long, overrides_with = "no_follow", requires = "path")]
        follow: bool,
        /// Stop going through symlinks.
        #[arg(long, overrides_with = "follow", requires = "path")]
        no_follow: bool,
        /// Skip the safety checks; remembered for this tree.
        ///
        /// They look at owner and permissions of every path as it is
        /// indexed; `scout recon` reports them.
        #[arg(long, overrides_with = "recon", requires = "path")]
        no_recon: bool,
        /// Do the safety checks again.
        #[arg(long, overrides_with = "no_recon", requires = "path")]
        recon: bool,
        /// Take the tree out of the index; your files are not touched.
        ///
        /// How often you used its paths is kept for a while and comes back
        /// if you index it again.
        #[arg(long, requires = "path")]
        forget: bool,
    },
    /// Search and print the matches, best first.
    ///
    /// Exits 1 when nothing matched.
    Query {
        /// What to look for.
        query: String,
        /// The most matches to print.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// `paths`, or `tsv`: rank, visits, path.
        #[arg(long, default_value = "paths")]
        format: String,
        /// End each path with NUL, for `xargs -0`.
        #[arg(long)]
        print0: bool,
    },
    /// Check who else can read or change your files.
    ///
    /// Looks at owners, permissions, credential files, links that lead out,
    /// ACLs and changed entry points of what is indexed. Prints a summary
    /// by kind of finding, worst first, and never changes anything. Exits 1
    /// when a finding at or above --fail-on is not accepted.
    #[command(args_conflicts_with_subcommands = true, subcommand_precedence_over_arg = true)]
    Recon {
        #[command(subcommand)]
        cmd: Option<ReconCmd>,
        /// Only this folder.
        path: Option<PathBuf>,
        /// Every path, not a summary.
        #[arg(long)]
        full: bool,
        /// Only this kind of finding, every path of it.
        #[arg(long, value_name = "NAME")]
        check: Option<String>,
        /// Only what appeared since the last run.
        ///
        /// Exits 1 when some of it is at or above --fail-on, so a script
        /// can ask for anything new.
        #[arg(long)]
        since_last: bool,
        /// Every path, and the findings you accepted.
        #[arg(long)]
        all: bool,
        /// Exit 1 from this severity on: `low`, `high` or `critical`.
        #[arg(long, value_name = "SEVERITY", default_value = "high")]
        fail_on: String,
        /// `human`, or `tsv` for scripts.
        ///
        /// The TSV fields: severity, check, first seen, last seen,
        /// accepted, path, detail.
        #[arg(long, default_value = "human")]
        format: String,
    },
    /// Say whether scout is set up right, and what is not.
    ///
    /// Looks at the config, its approval, the index and the environment.
    /// Never asks and never changes anything. Exits 1 when something is
    /// broken.
    Doctor {
        /// Everything it checked, for a bug report.
        #[arg(long)]
        full: bool,
        /// `human`, or `tsv` for scripts.
        #[arg(long, default_value = "human")]
        format: String,
    },
    /// Open an index file and print its size; recovers a damaged one.
    OpenDb {
        /// The file.
        path: PathBuf,
    },
    /// Run a command in a directory, then become a shell there. What tmux
    /// starts in a pane scout opened; not meant to be typed.
    #[command(hide = true)]
    PaneRun {
        #[arg(long)]
        cwd: PathBuf,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        argv: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ReconCmd {
    /// Mark a finding as meant to be so.
    ///
    /// It stays hidden until what it is about (permissions, owner, link
    /// target) changes.
    Accept {
        /// The path it is on.
        path: PathBuf,
        /// Its name, such as `group-writable`.
        check: String,
        /// Why it is fine.
        #[arg(long)]
        reason: String,
    },
    /// Take back an acceptance.
    Revoke {
        /// The path it is on.
        path: PathBuf,
        /// Its name.
        check: String,
    },
    /// Record a project's entry points, to be told when one changes.
    ///
    /// Makefile, package.json, Cargo.toml, shell scripts and git hooks.
    Baseline {
        /// The project's folder.
        path: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Some(Cmd::Index {
            path,
            hidden,
            no_hidden,
            follow,
            no_follow,
            no_recon,
            recon,
            forget,
        }) => {
            let pick = |on: bool, off: bool| {
                if on {
                    Some(true)
                } else if off {
                    Some(false)
                } else {
                    None
                }
            };
            let flags = scout::index::roots::WalkFlags {
                hidden: pick(hidden, no_hidden),
                follow: pick(follow, no_follow),
                recon: pick(recon, no_recon),
            };
            scout::commands::index(path, flags, forget)
        }
        Some(Cmd::Recon { cmd: Some(ReconCmd::Accept { path, check, reason }), .. }) => {
            scout::commands::recon::accept(&path, &check, &reason)
        }
        Some(Cmd::Recon { cmd: Some(ReconCmd::Revoke { path, check }), .. }) => {
            scout::commands::recon::revoke(&path, &check)
        }
        Some(Cmd::Recon { cmd: Some(ReconCmd::Baseline { path }), .. }) => {
            scout::commands::recon::baseline(&path)
        }
        Some(Cmd::Recon { cmd: None, path, full, check, since_last, all, fail_on, format }) => {
            scout::commands::recon(scout::commands::ReconArgs {
                path,
                check,
                format,
                fail_on,
                full,
                all,
                since_last,
            })
        }
        Some(Cmd::PaneRun { cwd, argv }) => scout::commands::pane_run(&cwd, &argv),
        Some(Cmd::OpenDb { path }) => scout::commands::open_db(path),
        Some(Cmd::Doctor { full, format }) => scout::commands::doctor(&format, full),
        Some(Cmd::Query { query, limit, format, print0 }) => {
            scout::commands::query(&query, limit, &format, print0)
        }
        None => scout::commands::picker(scout::commands::PickerArgs {
            session: cli.session,
            print_to: cli.print_to,
            no_tmux: cli.no_tmux,
            tmux_owned: cli.tmux_owned,
        }),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("scout: {err}");
            if let Some(hint) = err.hint() {
                eprintln!("scout: {hint}");
            }
            ExitCode::from(err.exit_code())
        }
    }
}
