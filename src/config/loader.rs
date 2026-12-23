//! The staged loader. Every stage is a hard gate; a failure at any stage
//! refuses the file. A parse failure halts: it never falls through to a
//! lower-precedence config, because the config the user is editing is
//! the one they expect to load.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::keys::{normalise_chord, Keys, Operation, PICKER_OWNED_KEYS};
use super::trust::{TrustStatus, TrustStore};
use super::{canonical, merge_with_defaults, trust, Config};
use crate::actions::template::is_posix_env_name;
use crate::actions::{Action, Kind, Mode, OnFailure, PaneOp, Step, Template, When};
use crate::platform::fs as pfs;
use crate::{Error, Result};

const SIZE_CAP: usize = 256 * 1024;
pub const SUPPORTED_SCHEMA: i64 = 2;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    schema_version: i64,
    #[serde(default)]
    scout: Option<toml::Table>,
    #[serde(default)]
    keys: Option<toml::Table>,
    #[serde(default, rename = "action")]
    actions: Vec<RawAction>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    keybinding: Option<String>,
    #[serde(default)]
    on_failure: Option<String>,
    #[serde(default)]
    unsafe_shell_template: Option<bool>,
    steps: Vec<toml::Table>,
    #[serde(default)]
    when: Option<RawWhen>,
}

/// The `when` clause as written. Unknown keys refuse the file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWhen {
    #[serde(default)]
    kind: Option<String>,
    /// A string or an array of strings.
    #[serde(default)]
    marker: Option<toml::Value>,
    #[serde(default)]
    ext: Option<Vec<String>>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    finding: Option<String>,
    #[serde(default)]
    mode: Option<String>,
}

/// Chords the picker itself uses; an action may not claim them. Only
/// what is genuinely handled belongs here: reserving a name that nothing
/// handles protects nothing and costs users a usable chord.
pub const PICKER_OWNED: [&str; 1] = ["ctrl-c"];

/// Full load: discovery, gates, trust, merge. `interactive` says whether
/// a trust prompt may be rendered; a required prompt without a terminal
/// refuses.
pub fn load(chain: &[PathBuf], trust_store_path: PathBuf, interactive: bool) -> Result<Config> {
    let Some(config_path) = discover(chain)? else {
        return Ok(Config::builtin_only());
    };
    load_file(&config_path, trust_store_path, interactive)
}

/// Discovery: the first entry whose final component opens as a regular
/// file without following a symlink. Symlinks and absent files fall
/// through; anything that opens is taken. Public so `doctor` can ask
/// which link wins rather than re-deriving the rules.
pub fn discover(chain: &[PathBuf]) -> Result<Option<PathBuf>> {
    for candidate in chain {
        match pfs::open_nofollow(candidate) {
            Ok(Some(_)) => return Ok(Some(candidate.clone())),
            Ok(None) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(None)
}

pub fn load_file(
    config_path: &Path,
    trust_store_path: PathBuf,
    interactive: bool,
) -> Result<Config> {
    // Open without following symlinks, cap at 256 KiB.
    let mut file = pfs::open_nofollow(config_path)?.ok_or_else(|| {
        Error::ConfigRefused(format!("{}: not a regular file", config_path.display()))
    })?;
    let mut buf = Vec::with_capacity(8 * 1024);
    file.by_ref().take(SIZE_CAP as u64 + 1).read_to_end(&mut buf)?;
    if buf.len() > SIZE_CAP {
        return Err(Error::ConfigRefused(format!(
            "{}: exceeds the 256 KiB config cap",
            config_path.display()
        )));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| Error::ConfigRefused(format!("{}: not valid UTF-8", config_path.display())))?;

    // Parse (toml errors carry line and column in Display).
    let raw: RawConfig = toml::from_str(&text).map_err(|err| Error::ConfigToml {
        path: config_path.to_path_buf(),
        message: err.to_string(),
    })?;

    // Schema version.
    if raw.schema_version != SUPPORTED_SCHEMA {
        return Err(Error::ConfigSchemaVersion {
            path: config_path.to_path_buf(),
            found: raw.schema_version,
            supported: SUPPORTED_SCHEMA,
        });
    }
    // `[scout]`: the session switch and how a session uses tmux. None of
    // these enter the trust hash: they change where the picker runs, not
    // what runs.
    let mut session = false;
    let mut tmux_policy = crate::tmux::Policy::default();
    let mut tmux_session = crate::tmux::DEFAULT_SESSION.to_string();
    let mut tmux_server = crate::tmux::Server::default();
    let mut option_letters = false;
    if let Some(scout_table) = &raw.scout {
        for (key, value) in scout_table {
            match (key.as_str(), value) {
                ("session", toml::Value::Boolean(b)) => session = *b,
                ("session", _) => {
                    return Err(validation(config_path, "[scout] session must be a boolean".into()))
                }
                ("tmux", toml::Value::String(s)) => match crate::tmux::Policy::parse(s) {
                    Some(policy) => tmux_policy = policy,
                    None => {
                        return Err(validation(
                            config_path,
                            format!(
                                "[scout] tmux = {s:?}: want \"auto\", \"never\" or \"require\""
                            ),
                        ))
                    }
                },
                ("tmux", _) => {
                    return Err(validation(
                        config_path,
                        "[scout] tmux must be a string: \"auto\", \"never\" or \"require\"".into(),
                    ))
                }
                ("tmux_session", toml::Value::String(s)) => {
                    if let Err(why) = crate::tmux::validate_session_name(s) {
                        return Err(validation(
                            config_path,
                            format!("[scout] tmux_session = {s:?}: {why}"),
                        ));
                    }
                    tmux_session = s.clone();
                }
                ("tmux_session", _) => {
                    return Err(validation(
                        config_path,
                        "[scout] tmux_session must be a string".into(),
                    ))
                }
                ("tmux_server", toml::Value::String(s)) => match crate::tmux::Server::parse(s) {
                    Some(server) => tmux_server = server,
                    None => {
                        return Err(validation(
                            config_path,
                            format!("[scout] tmux_server = {s:?}: want \"private\" or \"shared\""),
                        ))
                    }
                },
                ("tmux_server", _) => {
                    return Err(validation(
                        config_path,
                        "[scout] tmux_server must be a string: \"private\" or \"shared\"".into(),
                    ))
                }
                ("option_letters", toml::Value::Boolean(b)) => option_letters = *b,
                ("option_letters", _) => {
                    return Err(validation(
                        config_path,
                        "[scout] option_letters must be a boolean".into(),
                    ))
                }
                (other, _) => {
                    return Err(validation(
                        config_path,
                        format!(
                            "[scout]: unknown key `{other}` (settings: session, tmux, \
                             tmux_session, tmux_server, option_letters)"
                        ),
                    ))
                }
            }
        }
    }
    // `[keys]`: named operations on keys the user chose. Validated even
    // outside tmux; it is about the file, not the environment.
    let mut explicit: BTreeMap<Operation, String> = BTreeMap::new();
    if let Some(table) = &raw.keys {
        for (name, value) in table {
            let op = Operation::parse(name).ok_or_else(|| {
                validation(
                    config_path,
                    format!(
                        "[keys]: unknown operation `{name}` (want one of {})",
                        super::keys::ALL_OPERATIONS
                            .iter()
                            .map(|o| o.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            })?;
            let Some(text) = value.as_str() else {
                return Err(validation(config_path, format!("[keys] {name} must be a string")));
            };
            let chord = normalise_chord(text).ok_or_else(|| {
                validation(
                    config_path,
                    format!(
                        "[keys] {name} = `{text}` is not a key: use <mods>-<key> with ctrl, alt, shift \
                         and a letter, f1-f12, an arrow, home, end, pageup or pagedown"
                    ),
                )
            })?;
            if PICKER_OWNED_KEYS.contains(&chord.as_str()) {
                return Err(validation(
                    config_path,
                    format!("[keys] {name} = `{chord}` is a key the picker itself uses"),
                ));
            }
            if let Some((other, _)) = explicit.iter().find(|(_, k)| **k == chord) {
                return Err(validation(
                    config_path,
                    format!("[keys] {name} and {} both use `{chord}`", other.name()),
                ));
            }
            explicit.insert(op, chord);
        }
    }
    // The hashed form: only what the user wrote.
    let keys: BTreeMap<String, String> =
        explicit.iter().map(|(op, k)| (op.name().to_string(), k.clone())).collect();

    // Typed validation of every action.
    let mut warnings = Vec::new();
    let mut actions = Vec::with_capacity(raw.actions.len());
    for raw_action in &raw.actions {
        actions.push(validate_action(config_path, raw_action, &mut warnings)?);
    }
    // A name, a chord or `enter` may be shared only by actions that never
    // meet: one `mode = "session"`, the other `mode = "one-shot"`. Within
    // one run, two actions on one chord has no correct resolution
    // (choosing either makes the other silently dead), and two on one
    // name would confuse every message that names an action.
    for (i, action) in actions.iter().enumerate() {
        for other in &actions[..i] {
            if !action.modes_overlap(other) {
                continue;
            }
            if action.name == other.name {
                return Err(validation(
                    config_path,
                    format!(
                        "duplicate action name `{}` (two actions may share a name only when \
                         one is `mode = \"session\"` and the other `mode = \"one-shot\"`)",
                        action.name
                    ),
                ));
            }
            match (action.keybinding.as_deref(), other.keybinding.as_deref()) {
                (Some("enter"), Some("enter")) => {
                    return Err(validation(
                        config_path,
                        "more than one action binds `enter` (dispatch ambiguity)".into(),
                    ));
                }
                (Some(a), Some(b)) if a == b => {
                    return Err(validation(
                        config_path,
                        format!("keybinding `{a}` is claimed by more than one action"),
                    ));
                }
                _ => {}
            }
        }
    }
    // An explicit `[keys]` entry may not take an action's chord; a default
    // that would is dropped with a warning (the action was there first).
    // `[keys]` operations exist only in a session, so a chord an action
    // holds only in a one-shot run never meets them.
    let action_chords: Vec<String> = actions
        .iter()
        .filter(|a| a.offered_in(true))
        .filter_map(|a| a.keybinding.clone())
        .filter(|k| k != "enter")
        .collect();
    for (op, chord) in &explicit {
        if action_chords.contains(chord) {
            return Err(validation(
                config_path,
                format!("[keys] {} = `{chord}` is already an action's keybinding", op.name()),
            ));
        }
    }
    let resolved_keys = Keys::resolve(&explicit, &action_chords, &mut warnings);

    // Canonical projection, hash, trust.
    let hash = canonical::trust_hash(&actions, &keys);
    let mut store = TrustStore::load(trust_store_path)?;
    let status = store.status(config_path, &hash);
    match status {
        TrustStatus::Trusted => {}
        TrustStatus::New | TrustStatus::Changed { .. } => {
            if !(interactive && trust::tty_available()) {
                return Err(Error::TrustRequiresTty {
                    config: config_path.to_path_buf(),
                    hash,
                    store: store.store_path().to_path_buf(),
                });
            }
            if !trust::prompt(config_path, &actions, &keys, &status)? {
                return Err(Error::TrustDeclined);
            }
            store.record(config_path, &hash)?;
        }
    }

    // Merge with compiled defaults, user wins by name.
    Ok(Config {
        actions: merge_with_defaults(actions),
        warnings,
        source: Some(config_path.to_path_buf()),
        trust_hash: Some(hash),
        session,
        tmux: tmux_policy,
        tmux_session,
        tmux_server,
        option_letters,
        keys: resolved_keys,
    })
}

fn validation(path: &Path, message: String) -> Error {
    Error::ConfigInvalid { path: path.to_path_buf(), message }
}

fn validate_action(path: &Path, raw: &RawAction, warnings: &mut Vec<String>) -> Result<Action> {
    let name = &raw.name;
    let name_ok = !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !name_ok {
        return Err(validation(
            path,
            format!("action name `{name}` must be ASCII [A-Za-z0-9_-], length 1-64"),
        ));
    }

    let on_failure = match raw.on_failure.as_deref() {
        None | Some("abort") => OnFailure::Abort,
        Some("continue") => OnFailure::Continue,
        Some(other) => {
            return Err(validation(
                path,
                format!("action `{name}`: on_failure `{other}` (want abort|continue)"),
            ))
        }
    };

    // Normalised once, here: dispatch lower-cases the pressed key, so a
    // binding written `ctrl-C` would otherwise load cleanly and never fire.
    let keybinding = raw.keybinding.as_deref().map(str::to_ascii_lowercase);
    if let Some(binding) = keybinding.as_deref() {
        if binding != "enter" {
            let chord = binding
                .strip_prefix("alt-")
                .or_else(|| binding.strip_prefix("ctrl-"))
                .map(|rest| rest.len() == 1 && rest.chars().all(|c| c.is_ascii_alphabetic()))
                .unwrap_or(false);
            if binding == "tab" {
                // Permanent: `tab` opens the action pane, the only route to
                // every action without a binding.
                warnings.push(format!(
                    "action `{name}`: `tab` is reserved for the action pane and will not \
                     dispatch; use an alt- or ctrl- chord"
                ));
            } else if PICKER_OWNED.contains(&binding) {
                return Err(validation(
                    path,
                    format!(
                        "action `{name}`: binding `{binding}` is reserved by the picker; \
                         choose another chord"
                    ),
                ));
            } else if !chord {
                warnings.push(format!(
                    "action `{name}`: unknown keybinding `{binding}`; it will not dispatch"
                ));
            }
        }
    }

    if raw.steps.is_empty() || raw.steps.len() > 32 {
        return Err(validation(
            path,
            format!("action `{name}`: steps must number 1-32, got {}", raw.steps.len()),
        ));
    }

    let parse_template = |field: &str, value: &str| -> Result<Template> {
        Template::parse(value)
            .map_err(|e| validation(path, format!("action `{name}`, {field}: {e}")))
    };

    // The description is template-checked against the closed set but only
    // ever displayed.
    if let Some(description) = &raw.description {
        parse_template("description", description)?;
    }

    let mut steps = Vec::with_capacity(raw.steps.len());
    for (index, table) in raw.steps.iter().enumerate() {
        steps.push(validate_step(path, name, index, table, &parse_template)?);
    }

    let when = match &raw.when {
        Some(raw_when) => Some(validate_when(path, name, raw_when)?),
        None => None,
    };

    let unsafe_shell_template = raw.unsafe_shell_template.unwrap_or(false);
    // The `sh -c` shape is checked first: its payload, the command text,
    // is the one seam where placeholder-plus-prose is legal, bought by
    // the attestation. Elements after the text are the shell's positional
    // parameters (`sh -c 'grep "$1" .' sh {query}`): the shell never
    // parses them as code, so they fall under the single-slot rule like
    // any other argv element.
    for (index, step) in steps.iter().enumerate() {
        if let Step::Spawn { argv, .. } = step {
            let words: Vec<&str> = argv.iter().map(|t| t.raw.as_str()).collect();
            let shell_texts = shell_text_positions(&words);
            let templated_payload = shell_texts.iter().any(|&i| argv[i].has_placeholder())
                || (env_splits_a_string(&words) && argv.iter().any(|t| t.has_placeholder()));
            if templated_payload && !unsafe_shell_template {
                return Err(validation(
                    path,
                    format!(
                        "action `{name}`, step {index}: sh -c with placeholders requires \
                         unsafe_shell_template = true"
                    ),
                ));
            }
            for (i, element) in argv.iter().enumerate() {
                // Only the command text is exempt (attested above); the
                // positional parameters after it are ordinary elements.
                if shell_texts.contains(&i) {
                    continue;
                }
                if element.violates_single_slot() {
                    return Err(validation(
                        path,
                        format!(
                            "action `{name}`, step {index}: argv[{i}] `{}` mixes a placeholder \
                             with whitespace or shell metacharacters (single-slot rule)",
                            element.raw
                        ),
                    ));
                }
            }
        }
    }
    if unsafe_shell_template {
        // An audit trail for actions that cleared the ceremonial gate.
        tracing::warn!(action = %name, "config.unsafe_shell_template action loaded");
    }

    Ok(Action {
        name: name.clone(),
        description: raw.description.clone().unwrap_or_default(),
        keybinding,
        on_failure,
        unsafe_shell_template,
        steps,
        when,
        from_user_config: true,
    })
}

/// Where in `argv` a shell reads its command text: the element after the
/// options of a shell given `-c`, alone or in a cluster (`-lc`, `-ec`).
///
/// A shell is looked for at every position, not only the first, so one
/// behind `env`, `sudo`, `xargs` or any other program that runs its
/// arguments is found without a list of such programs. That can also match
/// an argument that merely spells a shell's name, which costs an
/// attestation; missing a real one would run a filename as code.
fn shell_text_positions(argv: &[&str]) -> Vec<usize> {
    let mut texts = Vec::new();
    for at in 0..argv.len() {
        match shell_kind(argv[at]) {
            // Shells disagree on whether the name after `-o` is part of the
            // same word, so both readings count.
            Some(ShellKind::Classic) => {
                texts.extend(shell_text_after(argv, at, true));
                texts.extend(shell_text_after(argv, at, false));
            }
            Some(ShellKind::Fish) => texts.extend(fish_texts(argv, at)),
            None => {}
        }
    }
    texts
}

enum ShellKind {
    Classic,
    Fish,
}

fn shell_kind(word: &str) -> Option<ShellKind> {
    // `bash-5.2` and `ksh93` are the shells they are named after.
    let name =
        program_name(word).trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-'));
    match name {
        "fish" => Some(ShellKind::Fish),
        "sh" | "bash" | "rbash" | "dash" | "ash" | "zsh" | "rzsh" | "ksh" | "rksh" | "mksh"
        | "lksh" | "pdksh" | "yash" | "posh" | "csh" | "tcsh" => Some(ShellKind::Classic),
        _ => None,
    }
}

/// Bash's long options, which it also takes with a single dash: read as a
/// cluster, `-norc` would hold a `c` and `-login` an `o`.
const BASH_LONG_OPTIONS: [&str; 15] = [
    "debug",
    "debugger",
    "dump-po-strings",
    "dump-strings",
    "help",
    "init-file",
    "login",
    "noediting",
    "noprofile",
    "norc",
    "posix",
    "pretty-print",
    "rcfile",
    "restricted",
    "verbose",
];

fn shell_text_after(argv: &[&str], shell: usize, o_takes_next: bool) -> Option<usize> {
    let mut takes_command = false;
    let mut at = shell + 1;
    while let Some(&word) = argv.get(at) {
        at += 1;
        if word == "--" || word == "-" {
            break;
        }
        let long = word.trim_start_matches('-');
        if word.starts_with("--") || (word.starts_with('-') && BASH_LONG_OPTIONS.contains(&long)) {
            // The two long options whose value is the next element.
            if matches!(long, "rcfile" | "init-file") {
                at += 1;
            }
        } else if let Some(cluster) = word.strip_prefix(['-', '+']) {
            takes_command |= cluster.contains('c');
            if o_takes_next {
                // Each `o` (or bash's `O`) names an option in the next element.
                at += cluster.chars().filter(|c| matches!(c, 'o' | 'O')).count();
            }
        } else {
            at -= 1;
            break;
        }
    }
    (takes_command && at < argv.len()).then_some(at)
}

/// Fish takes command text from `-c` and `-C`, from their long names or any
/// abbreviation of them, attached or as the next element, more than once.
fn fish_texts(argv: &[&str], shell: usize) -> Vec<usize> {
    let mut texts = Vec::new();
    for at in shell + 1..argv.len() {
        let word = argv[at];
        let attached = if word.starts_with("--") {
            let (name, value) = word.split_once('=').map_or((word, false), |(n, _)| (n, true));
            if !(abbreviates(name, "--command") || abbreviates(name, "--init-command")) {
                continue;
            }
            value
        } else {
            let Some(cluster) = word.strip_prefix('-') else { continue };
            let Some(flag) = cluster.find(['c', 'C']) else { continue };
            flag + 1 < cluster.len()
        };
        let text = if attached { at } else { at + 1 };
        if text < argv.len() {
            texts.push(text);
        }
    }
    texts
}

/// Whether `given` is `long` or a shortening of it, as getopt accepts.
fn abbreviates(given: &str, long: &str) -> bool {
    given.len() > 2 && long.starts_with(given)
}

/// `env -S` splits one element into a command line of its own, so a shell
/// can hide inside it where the argv scan does not see one.
fn env_splits_a_string(argv: &[&str]) -> bool {
    argv.iter().enumerate().any(|(at, word)| {
        program_name(word) == "env"
            && argv[at + 1..].iter().any(|option| {
                abbreviates(option.split('=').next().unwrap_or(option), "--split-string")
                    || (option.starts_with('-')
                        && !option.starts_with("--")
                        && option.contains('S'))
            })
    })
}

fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// A file name a marker may name: one path component, no separators.
fn is_marker_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.contains('/') && name != "." && name != ".."
}

/// A recon check name: lowercase words joined by hyphens.
fn is_check_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().next().map(|b| b.is_ascii_lowercase()).unwrap_or(false)
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn validate_when(path: &Path, action: &str, raw: &RawWhen) -> Result<When> {
    let bad = |message: String| validation(path, format!("action `{action}`, when: {message}"));

    let kind = match raw.kind.as_deref() {
        None => None,
        Some(k) => {
            Some(Kind::parse(k).ok_or_else(|| bad(format!("kind `{k}` (want repo|dir|file)")))?)
        }
    };
    let marker: Vec<String> = match &raw.marker {
        None => Vec::new(),
        Some(toml::Value::String(s)) => vec![s.clone()],
        Some(toml::Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    toml::Value::String(s) => out.push(s.clone()),
                    _ => return Err(bad("`marker` entries must be strings".into())),
                }
            }
            out
        }
        Some(_) => return Err(bad("`marker` must be a string or an array of strings".into())),
    };
    for m in &marker {
        if !is_marker_name(m) {
            return Err(bad(format!("marker `{m}` must be a bare file name")));
        }
    }
    if raw.marker.is_some() && marker.is_empty() {
        return Err(bad("`marker` must name at least one file".into()));
    }
    let ext = raw.ext.clone().unwrap_or_default();
    for e in &ext {
        if e.is_empty() || e.starts_with('.') || e.contains('/') {
            return Err(bad(format!("ext `{e}` must be an extension without the dot")));
        }
    }
    if raw.ext.is_some() && ext.is_empty() {
        return Err(bad("`ext` must name at least one extension".into()));
    }
    if let Some(g) = &raw.glob {
        if g.is_empty() {
            return Err(bad("`glob` must not be empty".into()));
        }
    }
    if let Some(f) = &raw.finding {
        if !is_check_name(f) {
            return Err(bad(format!(
                "finding `{f}` must be a check name like `world-writable-dir`"
            )));
        }
    }
    let mode = match raw.mode.as_deref() {
        None => None,
        Some(m) => {
            Some(Mode::parse(m).ok_or_else(|| bad(format!("mode `{m}` (want session|one-shot)")))?)
        }
    };
    if kind.is_none()
        && marker.is_empty()
        && ext.is_empty()
        && raw.glob.is_none()
        && raw.finding.is_none()
        && mode.is_none()
    {
        return Err(bad("an empty `when = {}` means always; omit it instead".into()));
    }
    let home = crate::platform::xdg::home().map(|h| h.display().to_string()).unwrap_or_default();
    When::new(kind, marker, ext, raw.glob.clone(), raw.finding.clone(), mode, &home).map_err(bad)
}

fn validate_step(
    path: &Path,
    action: &str,
    index: usize,
    table: &toml::Table,
    parse_template: &dyn Fn(&str, &str) -> Result<Template>,
) -> Result<Step> {
    let bad =
        |message: String| validation(path, format!("action `{action}`, step {index}: {message}"));

    let kind = table
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("missing string field `kind`".into()))?;

    let allowed: &[&str] = match kind {
        "spawn" => &["kind", "argv", "wait", "cwd", "pause", "pane"],
        "print" => &["kind", "format"],
        "env" => &["kind", "set"],
        other => return Err(bad(format!("unknown step kind `{other}` (want spawn|print|env)"))),
    };
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(bad(format!("field `{key}` is not valid on a `{kind}` step")));
        }
    }

    match kind {
        "spawn" => {
            let argv_value =
                table.get("argv").ok_or_else(|| bad("spawn requires `argv`".into()))?;
            let argv_list = argv_value.as_array().ok_or_else(|| {
                bad("`argv` must be an array of strings (single-string argv is refused)".into())
            })?;
            // An empty argv is only a thing with `pane`: the pane is then
            // a shell at `cwd`. Everywhere else there is nothing to run.
            if argv_list.is_empty() && table.get("pane").is_none() {
                return Err(bad(
                    "`argv` must have at least one element (an empty argv opens a shell only \
                     with `pane`)"
                        .into(),
                ));
            }
            let mut argv = Vec::with_capacity(argv_list.len());
            for (i, element) in argv_list.iter().enumerate() {
                let s =
                    element.as_str().ok_or_else(|| bad(format!("argv[{i}] must be a string")))?;
                argv.push(parse_template(&format!("argv[{i}]"), s)?);
            }
            let wait = match table.get("wait") {
                None => true,
                Some(toml::Value::Boolean(b)) => *b,
                Some(_) => return Err(bad("`wait` must be a boolean".into())),
            };
            let cwd = match table.get("cwd") {
                None => None,
                Some(toml::Value::String(s)) => Some(parse_template("cwd", s)?),
                Some(_) => return Err(bad("`cwd` must be a string".into())),
            };
            let pause = match table.get("pause") {
                None => true,
                Some(toml::Value::Boolean(b)) => *b,
                Some(_) => return Err(bad("`pause` must be a boolean".into())),
            };
            let pane = match table.get("pane") {
                None => None,
                Some(toml::Value::String(s)) => Some(PaneOp::parse(s).ok_or_else(|| {
                    bad(format!("pane `{s}` (want split-right|split-down|new-window)"))
                })?),
                Some(_) => return Err(bad("`pane` must be a string".into())),
            };
            if pane.is_some() {
                // A pane is not waited for and cannot pause: scout stays
                // in its own pane while the command runs in the new one.
                if table.get("wait").is_some_and(|w| w.as_bool() == Some(true)) {
                    return Err(bad("`pane` cannot be combined with `wait = true`".into()));
                }
                if table.get("pause").is_some() {
                    return Err(bad("`pane` cannot be combined with `pause`".into()));
                }
            }
            Ok(Step::Spawn { argv, wait, cwd, pause, pane })
        }
        "print" => {
            let format = table
                .get("format")
                .and_then(|v| v.as_str())
                .ok_or_else(|| bad("print requires string `format`".into()))?;
            Ok(Step::Print { format: parse_template("format", format)? })
        }
        "env" => {
            let set = table
                .get("set")
                .and_then(|v| v.as_table())
                .ok_or_else(|| bad("env requires table `set`".into()))?;
            if set.is_empty() {
                return Err(bad("env `set` must have at least one entry".into()));
            }
            let mut bindings = Vec::with_capacity(set.len());
            for (env_name, value) in set {
                if !is_posix_env_name(env_name) {
                    return Err(bad(format!("env name `{env_name}` violates POSIX convention")));
                }
                let value = value
                    .as_str()
                    .ok_or_else(|| bad(format!("env value for `{env_name}` must be a string")))?;
                bindings
                    .push((env_name.clone(), parse_template(&format!("set.{env_name}"), value)?));
            }
            Ok(Step::Env { set: bindings })
        }
        _ => unreachable!(),
    }
}
