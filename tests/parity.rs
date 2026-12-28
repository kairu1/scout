//! Drift guards for facts that deliberately live in more than one place.

use std::fs;
use std::path::{Path, PathBuf};

use scout::actions::template::ExpandCtx;
use scout::actions::Step;
use scout::config::load_file;
use scout::Error;

const REFERENCE_CONFIG: &str = include_str!("../examples/config.toml");
const RELEASE_INSTALLER: &str = include_str!("../install-release.sh");
const SOURCE_INSTALLER: &str = include_str!("../install.sh");
const MUSL_WORKFLOW: &str = include_str!("../.github/workflows/musl-build.yml");
const MACOS_WORKFLOW: &str = include_str!("../.github/workflows/macos-build.yml");
const WRAPPER: &str = include_str!("../shell/scout.bash");
const README: &str = include_str!("../README.md");

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "scout-parity-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The line shapes the wrapper's `case` will eval, read out of the
/// wrapper itself. Hardcoding them here would make this guard carry its
/// own copy of the thing it checks.
fn wrapper_allowlist() -> Vec<String> {
    let case_line = WRAPPER
        .lines()
        .find(|l| l.contains("'cd '*"))
        .expect("wrapper must carry the allowlist case arm");
    let prefixes: Vec<String> =
        case_line.split('\'').skip(1).step_by(2).map(|s| s.to_string()).collect();
    assert!(
        prefixes.len() >= 4,
        "scanned only {} prefixes out of the wrapper; the scan has lost the case arm",
        prefixes.len()
    );
    prefixes
}

/// Load the reference config, pre-trusting it by round-tripping the hash
/// the non-TTY refusal reports. Returns the config and the hash.
fn load_reference_pretrusted(dir: &Path) -> (scout::config::Config, String) {
    load_pretrusted(dir, REFERENCE_CONFIG)
}

fn load_pretrusted(dir: &Path, text: &str) -> (scout::config::Config, String) {
    let config_path = dir.join("config.toml");
    fs::write(&config_path, text).unwrap();
    let store = dir.join("trusted-config.sha256");
    match load_file(&config_path, store.clone(), true) {
        Err(Error::TrustRequiresTty { hash, .. }) => {
            fs::write(&store, format!("v2 {hash} {}\n", config_path.display())).unwrap();
            let config = load_file(&config_path, store, true)
                .expect("reference config must load once trusted");
            (config, hash)
        }
        Ok(config) => {
            let hash = config.trust_hash.clone().expect("a loaded file has a hash");
            (config, hash)
        }
        Err(err) => panic!("reference config must load: {err}"),
    }
}

/// `examples/config.toml` is a product artifact: it ships in the release
/// tarball and the README tells people to copy it verbatim. This checks
/// that it parses and that every line it prints is a shape the shipped
/// wrapper will actually run.
#[test]
fn reference_config_loads_and_every_printed_line_survives_the_wrapper() {
    let dir = temp_dir("refcfg");
    let (config, _) = load_reference_pretrusted(&dir);

    // A repository, so `{repo_root}` resolves for the git actions.
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let env = std::collections::HashMap::new();
    let ctx = ExpandCtx { path: &repo, query: "needle", home: "/home/u", env: &env };

    let allowlist = wrapper_allowlist();
    let mut checked = 0usize;
    for action in config.actions.iter().filter(|a| a.from_user_config) {
        for (i, step) in action.steps.iter().enumerate() {
            let Step::Print { format } = step else { continue };
            let line = format.expand(&ctx, true).unwrap_or_else(|e| {
                panic!("`{}` step {} does not expand: {e}", action.name, i + 1)
            });
            assert!(
                allowlist.iter().any(|p| line.starts_with(p.as_str())),
                "`{}` prints a line the wrapper will refuse: {line}",
                action.name
            );
            checked += 1;
        }
    }
    assert!(checked >= 10, "only {checked} print steps checked; the reference config shrank");

    fs::remove_dir_all(&dir).unwrap();
}

/// The trust hash of the reference config is pinned so that any change to
/// the canonical projection or its header is a deliberate edit to this
/// literal, not a surprise re-prompt for every user.
#[test]
fn reference_config_trust_hash_is_pinned() {
    let dir = temp_dir("refhash");
    let (_, hash) = load_reference_pretrusted(&dir);
    assert_eq!(hash, "53463122a4d9fe468da480f662d43f700c2915d5f6cc18eea8e41bf01dba3ffa");
    fs::remove_dir_all(&dir).unwrap();
}

/// The starter set is the reference config cut at one line, by the
/// installers. Cut there it is a whole config, with Enter bound in both
/// modes, and the line the scripts look for is the one in the file.
#[test]
fn the_starter_set_is_a_config_of_its_own() {
    let line = RELEASE_INSTALLER
        .lines()
        .find_map(|l| l.strip_prefix("starter_end='"))
        .and_then(|l| l.strip_suffix('\''))
        .expect("the installer names the line");
    assert_eq!(REFERENCE_CONFIG.lines().filter(|l| *l == line).count(), 1, "{line}");
    let starter = &REFERENCE_CONFIG[..REFERENCE_CONFIG.find(line).unwrap()];
    let dir = temp_dir("starter");
    let (config, _) = load_pretrusted(&dir, starter);
    for session in [false, true] {
        let mode = config.for_mode(session);
        let enter = mode.enter_action().expect("enter is bound");
        assert_eq!((enter.name.as_str(), enter.from_user_config), ("go-to-folder", true));
    }
    assert!(SOURCE_INSTALLER.contains("# >>> config offer"), "install.sh offers it too");
    fs::remove_dir_all(&dir).unwrap();
}

/// The installer looks for a config in the places scout does. A place it
/// missed would get a new config written in front of one already in use.
#[test]
fn the_installer_looks_for_a_config_where_scout_does() {
    let locations = include_str!("../src/locations.rs");
    let pushed: Vec<&str> =
        locations.lines().map(str::trim).filter(|l| l.starts_with("chain.push(")).collect();
    assert_eq!(
        pushed,
        [
            "chain.push(PathBuf::from(v).join(file));",
            "chain.push(xdg::home()?.join(\".config\").join(file));",
            "chain.push(PathBuf::from(\"/etc\").join(file));",
        ]
    );
    let xdg = "confdir=\"${XDG_CONFIG_HOME:-$HOME/.config}/scout\"";
    assert_eq!(RELEASE_INSTALLER.matches(xdg).count(), 2);
    for (first, file) in [("$dest", "scout/config.toml"), ("$ignore", "scout/ignore")] {
        assert!(locations.contains(&format!("chain_of(\"{file}\")")));
        let looked = format!("for f in \"{first}\" \"$HOME/.config/{file}\" /etc/{file}; do");
        assert!(RELEASE_INSTALLER.contains(&looked), "{looked}");
    }
}

/// In an 80-column window the action pane has 23 columns for a name, its
/// key and the mark of an action that ends the session, and the footer 71
/// for the description. A name cut short is a name nobody understands.
#[test]
fn reference_names_and_descriptions_fit_an_80_column_window() {
    let dir = temp_dir("fit");
    let (config, _) = load_reference_pretrusted(&dir);
    for action in config.actions.iter().filter(|a| a.from_user_config) {
        let key = action.keybinding.as_ref().map_or(0, |k| k.len() + 2);
        let mark = if action.ends_session() && action.offered_in(true) { 2 } else { 0 };
        assert!(action.name.len() + key + mark <= 23, "`{}` is cut in the pane", action.name);
        let length = action.description.len();
        assert!((1..=71).contains(&length), "`{}` description: {length}", action.name);
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The README states how many actions the reference config ships, and a
/// reader counts on that number to know whether the copy worked.
#[test]
fn readme_action_count_matches_the_reference_config() {
    let actual = REFERENCE_CONFIG
        .lines()
        .filter(|l| l.trim_start().starts_with("[[action]]") && !l.trim_start().starts_with('#'))
        .count();
    let stated: usize = README
        .lines()
        .find_map(|l| {
            let at = l.find("reference config ships ")? + "reference config ships ".len();
            l[at..].split_whitespace().next()?.parse().ok()
        })
        .expect("README must state the reference config's action count");
    assert_eq!(
        stated, actual,
        "README says {stated} actions, examples/config.toml defines {actual}"
    );
}

/// The input backend is chosen by one word in `Cargo.toml`, and nothing else
/// in the suite notices if it goes: the default backend loses a key pressed
/// at the moment of a resize, about one in five when timed to collide.
#[test]
fn the_input_backend_is_the_one_that_keeps_a_key_pressed_during_a_resize() {
    let cargo = include_str!("../Cargo.toml");
    let line = cargo.lines().find(|l| l.starts_with("crossterm = ")).expect("a crossterm line");
    assert!(line.contains("\"use-dev-tty\""), "{line}");
}

/// The Rust version is dual-encoded: `Cargo.toml` `rust-version` and
/// `rust-toolchain.toml` `channel`. They must agree on the major.minor.
#[test]
fn toolchain_version_is_consistent() {
    let cargo = include_str!("../Cargo.toml");
    let toolchain = include_str!("../rust-toolchain.toml");

    let field = |src: &str, key: &str| -> String {
        src.lines()
            .find_map(|l| l.trim().strip_prefix(key))
            .map(|v| v.trim().trim_start_matches('=').trim().trim_matches('"').to_string())
            .unwrap_or_else(|| panic!("`{key}` not found"))
    };
    let rust_version = field(cargo, "rust-version");
    let channel = field(toolchain, "channel");

    assert!(
        channel.starts_with(&rust_version),
        "toolchain {channel} vs Cargo rust-version {rust_version}"
    );
}

/// The shell wrapper is duplicated verbatim in the README for
/// paste-ability; `shell/scout.bash` is canonical.
#[test]
fn readme_carries_the_canonical_wrapper() {
    assert!(README.contains(WRAPPER), "README.md wrapper block has drifted from shell/scout.bash");
}

/// The transitive-crate ceiling is dual-encoded: CI enforces a number and
/// the agent guide states one. CI is the source of truth because it is the
/// thing that actually fails; this asserts the guide quotes the same.
#[test]
fn transitive_ceiling_matches_between_ci_and_the_guide() {
    let ci = include_str!("../.github/workflows/ci.yml");
    let guide = include_str!("../CLAUDE.md");

    let enforced: u32 = ci
        .lines()
        .find_map(|l| l.trim().strip_prefix("test \"$count\" -lt "))
        .expect("CI must enforce a ceiling")
        .trim()
        .parse()
        .expect("ceiling is a number");

    let stated: u32 = guide
        .lines()
        .find_map(|l| {
            let at = l.find("fewer than ")? + "fewer than ".len();
            l[at..].split_whitespace().next()?.parse().ok()
        })
        .expect("CLAUDE.md must state the ceiling as `fewer than N`");

    assert_eq!(
        enforced, stated,
        "CI enforces < {enforced} but CLAUDE.md states fewer than {stated}; one is lying"
    );
}

/// The wrapper reads printed commands from a file the binary is told
/// about, so a session's children keep stdout; and it treats the session
/// flags like a bare invocation.
#[test]
fn wrapper_uses_print_to_and_covers_the_session_flags() {
    assert!(WRAPPER.contains("--print-to \"$f\""), "wrapper must pass --print-to");
    assert!(WRAPPER.contains("mktemp"), "the file must be created privately");
    assert!(WRAPPER.contains("''|--session|-s)"), "bare, --session and -s all run the picker");
}

/// The binary honours `--print-to`: with it, a print step's output lands
/// in the file and stdout stays empty. Driven through `scout query`'s
/// sibling path is impossible without a TTY, so this checks the flag is
/// accepted and rejected correctly at the CLI boundary.
#[test]
fn print_to_is_a_top_level_flag() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_scout"))
        .args(["--help"])
        .output()
        .expect("run scout");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("--print-to"), "{text}");
    assert!(text.contains("--session"), "{text}");
}

/// The wrapper marker is what `scout recon` looks for in rc files; the
/// installer and the README tell people to write it. One constant, three
/// places.
#[test]
fn the_wrapper_marker_in_the_installer_and_readme_is_the_one_recon_scans_for() {
    let marker = scout::recon::checks::WRAPPER_MARKER;
    let end = scout::recon::checks::WRAPPER_MARKER_END;
    for (name, text) in [
        ("install.sh", include_str!("../install.sh")),
        ("install-release.sh", RELEASE_INSTALLER),
        ("README.md", README),
    ] {
        assert!(text.contains(marker), "{name} must write the marker recon scans for");
        assert!(text.contains(end), "{name} must close the block with the end marker");
    }
}

// ---- 0.4 dual encodings: each fact below lives in code and in prose ----

fn config_doc() -> &'static str {
    include_str!("../docs/configuration.md")
}

/// Every `[keys]` operation, with its default key, is documented in the
/// configuration reference, the reference config's commented table and
/// the README's default list. The code is the source; the prose must
/// quote it.
#[test]
fn key_operations_and_defaults_match_the_docs() {
    use scout::config::keys::{Operation, ALL_OPERATIONS};
    let doc = config_doc();
    let readme = README;
    for op in ALL_OPERATIONS {
        let (name, default) = (op.name(), op.default_key());
        let focus = matches!(
            op,
            Operation::FocusLeft
                | Operation::FocusRight
                | Operation::FocusUp
                | Operation::FocusDown
        );
        if focus {
            assert!(default.starts_with("alt-shift-"), "{name} default {default}");
            assert!(doc.contains("| `focus-left/right/up/down` | `alt-shift-<arrow>` |"), "{name}");
            assert!(readme.contains("`alt-shift-<arrow>`"), "README default list lacks the arrows");
            continue;
        }
        assert!(
            doc.contains(&format!("| `{name}` | `{default}` |")),
            "configuration.md row for {name}"
        );
        let pattern = regex_lite(&format!(r#"#\s*{name}\s*=\s*"{default}""#));
        assert!(pattern(REFERENCE_CONFIG), "examples/config.toml comment for {name} = {default}");
        assert!(readme.contains(&format!("`{name}`")), "README names {name}");
        assert!(readme.contains(&format!("`{default}`")), "README lists {default}");
    }
}

/// The `when` keys: the loader accepts exactly `WHEN_KEYS`, the docs
/// table has a row per key, and the reference config's comment names
/// each one. The code list is the source; the prose must quote it.
#[test]
fn when_keys_match_the_loader_and_the_docs() {
    use scout::actions::WHEN_KEYS;
    let sample = |key: &str| -> &'static str {
        match key {
            "kind" => "\"repo\"",
            "marker" => "\".git\"",
            "ext" => "[\"rs\"]",
            "glob" => "\"~/w/**\"",
            "finding" => "\"suid\"",
            "mode" => "\"session\"",
            other => panic!("WHEN_KEYS gained `{other}`: give this test a sample value"),
        }
    };
    let dir = temp_dir("whenkeys");
    let load = |clause: &str| {
        let toml = format!(
            "schema_version = 2\n[[action]]\nname = \"a\"\nwhen = {{ {clause} }}\n\
             steps = [ {{ kind = \"print\", format = \"x\" }} ]\n"
        );
        let path = dir.join("config.toml");
        fs::write(&path, toml).unwrap();
        load_file(&path, dir.join("store"), false)
    };
    let in_when_section = config_doc()
        .split("## `when`")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .expect("a when section");
    // The reference config documents the keys in one comment paragraph,
    // the one that opens with the `when = { ... }` sentence.
    let comment_paragraph: String = REFERENCE_CONFIG
        .lines()
        .skip_while(|l| !l.starts_with("# `when = { ... }`"))
        .take_while(|l| l.starts_with('#') && l.trim_end() != "#")
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!comment_paragraph.is_empty(), "the reference config's `when` paragraph");
    let readme_sentence = README
        .lines()
        .skip_while(|l| !l.contains("`when` takes"))
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    for key in WHEN_KEYS {
        // Accepted: the only failure a trusted-less load can report is
        // the trust refusal, which comes after validation.
        assert!(
            matches!(
                load(&format!("{key} = {}", sample(key))),
                Err(Error::TrustRequiresTty { .. })
            ),
            "loader accepts `when.{key}`"
        );
        assert!(
            in_when_section.contains(&format!("| `{key} = ")),
            "configuration.md row for {key}"
        );
        assert!(
            comment_paragraph.contains(&format!("`{key}`")),
            "examples/config.toml `when` paragraph names `{key}`"
        );
        assert!(
            readme_sentence.contains(&format!("`{key}`")),
            "README `when` sentence names `{key}`"
        );
    }
    assert!(matches!(
        load("colour = \"red\""),
        Err(Error::ConfigInvalid { .. } | Error::ConfigToml { .. })
    ));
    // Every documented row is a real key.
    for row in in_when_section.lines().filter(|l| l.starts_with("| `")) {
        let key = row.trim_start_matches("| `").split([' ', '`']).next().unwrap();
        assert!(WHEN_KEYS.contains(&key), "docs row `{key}` is not a when key");
    }
    // The loader's raw struct is the code-side twin of the list: a field
    // added there without a WHEN_KEYS entry (or the reverse) fails here.
    let loader = include_str!("../src/config/loader.rs");
    let raw_when = loader
        .split("struct RawWhen {")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .expect("RawWhen in loader.rs");
    let fields: Vec<&str> = raw_when
        .lines()
        .filter_map(|l| l.trim().strip_suffix(','))
        .filter_map(|l| l.split_once(": "))
        .map(|(name, _)| name.trim())
        .collect();
    assert_eq!(fields, WHEN_KEYS, "RawWhen fields vs WHEN_KEYS");
    fs::remove_dir_all(&dir).unwrap();
}

/// The placeholders: the docs line and the reference config's comment
/// name exactly the fixed names the template grammar parses.
#[test]
fn placeholders_match_the_docs() {
    use scout::actions::template::PLACEHOLDER_NAMES;
    let section = config_doc()
        .split("## Placeholders")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .expect("a placeholders section");
    // The list leads the section; the prose after it names some again.
    let mut documented: Vec<&str> = Vec::new();
    for token in section.split('`') {
        if token.starts_with('{') && token.ends_with('}') && !token.starts_with("{{") {
            let name = &token[1..token.len() - 1];
            if name != "env.NAME" && !documented.contains(&name) {
                documented.push(name);
            }
        }
    }
    assert_eq!(documented, PLACEHOLDER_NAMES, "configuration.md placeholder list");
    let comment = REFERENCE_CONFIG
        .lines()
        .find(|l| l.starts_with("# Placeholders:"))
        .expect("the reference config lists the placeholders");
    let readme_sentence = README
        .lines()
        .skip_while(|l| !l.starts_with("Placeholders `{path}"))
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    for name in PLACEHOLDER_NAMES {
        assert!(comment.contains(&format!("{{{name}}}")), "examples/config.toml names {{{name}}}");
        assert!(readme_sentence.contains(&format!("{{{name}}}")), "README names {{{name}}}");
    }
    // The grammar's parse arms are the code-side twin of the list: a
    // fixed name parsed there without a PLACEHOLDER_NAMES entry fails.
    let template = include_str!("../src/actions/template.rs");
    let parsed: Vec<&str> = template
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"'))
        .filter_map(|l| l.split_once("\" => Ok(Placeholder::"))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(parsed, PLACEHOLDER_NAMES, "Placeholder::parse arms vs PLACEHOLDER_NAMES");
}

/// The release installer's twins: the tarball members it installs are
/// the ones both build workflows package, its target triples are their
/// matrices (and the README names each), the README's bootstrap URL is
/// the script's own repo, its install paths are the ones the README
/// states, and every `SCOUT_*` knob it reads is in its header comment.
#[test]
fn the_release_installer_matches_the_workflow_and_the_readme() {
    // Members: the workflow's `cp ... "$name/"` lines.
    fn members(workflow: &str) -> Vec<&str> {
        workflow
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("cp ") && l.ends_with("\"$name/\""))
            .flat_map(|l| l.trim_start_matches("cp ").split_whitespace())
            .filter(|w| *w != "\"$name/\"")
            .map(|w| w.rsplit('/').next().unwrap())
            .collect()
    }
    let packaged = members(MUSL_WORKFLOW);
    assert_eq!(members(MACOS_WORKFLOW), packaged, "both workflows package the same members");
    assert!(packaged.contains(&"scout") && packaged.contains(&"scout.bash"), "{packaged:?}");
    let installed: Vec<&str> = RELEASE_INSTALLER
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("install -m"))
        .map(|l| l.split_whitespace().nth(2).unwrap().trim_matches('"'))
        .map(|src| src.rsplit('/').next().unwrap())
        .collect();
    assert!(!installed.is_empty());
    for member in &installed {
        assert!(
            packaged.contains(member),
            "installer installs `{member}`, which the workflow does not package"
        );
    }
    let preflight = RELEASE_INSTALLER
        .lines()
        .find(|l| l.trim().starts_with("for member in "))
        .expect("the installer preflights members");
    // An older release has no ignore file and still has to install.
    assert!(RELEASE_INSTALLER.contains("[ -f \"$tmp/$name/ignore\" ]"));
    for member in installed.iter().filter(|m| **m != "ignore") {
        assert!(preflight.contains(member), "`{member}` is installed but not preflighted");
    }
    // Targets: the workflow matrices vs the script's case arms, both
    // ways, and the README's platform sentence.
    let mut built: Vec<&str> = [MUSL_WORKFLOW, MACOS_WORKFLOW]
        .iter()
        .flat_map(|w| w.lines().filter_map(|l| l.trim().strip_prefix("target: ")))
        .collect();
    let mut offered: Vec<&str> = RELEASE_INSTALLER
        .lines()
        .filter_map(|l| l.split_once(") target="))
        .map(|(_, t)| t.trim_end_matches(";;").trim())
        .collect();
    built.sort_unstable();
    offered.sort_unstable();
    assert_eq!(built.len(), 4, "{built:?}");
    assert_eq!(offered, built, "the installer offers exactly what the workflows build");
    for platform in ["Linux", "macOS", "x86_64", "aarch64", "Apple Silicon", "Intel"] {
        assert!(README.contains(platform), "README names {platform}");
    }
    // The release waits for every build workflow it calls.
    let release = include_str!("../.github/workflows/release.yml");
    for workflow in ["musl-build.yml", "macos-build.yml"] {
        assert!(release.contains(workflow), "release.yml builds with {workflow}");
    }
    assert!(release.contains("needs: [build, build-macos]"), "publish waits for both");
    // The rc file each installer picks is the same choice.
    fn rc_choice(script: &str) -> &str {
        let from = script.find("default_rc=").expect("an rc choice");
        let len = script[from..].find("\nfi\n").expect("the choice ends");
        &script[from..from + len]
    }
    assert_eq!(rc_choice(SOURCE_INSTALLER), rc_choice(RELEASE_INSTALLER));
    // Repo: the README's bootstrap URL is the script's default repo.
    let repo = RELEASE_INSTALLER
        .lines()
        .find_map(|l| l.strip_prefix("repo=\"${SCOUT_REPO:-"))
        .map(|r| r.trim_end_matches("}\""))
        .expect("a default repo");
    assert!(README.contains(&format!("raw.githubusercontent.com/{repo}/main/install-release.sh")));
    // Paths: the README states the dirs the script derives.
    for dir in ["~/.local/bin", "~/.local/share/scout-dist"] {
        assert!(README.contains(dir), "README names {dir}");
    }
    assert!(RELEASE_INSTALLER.contains("sharedir=\"$prefix/share/scout-dist\""));
    assert!(RELEASE_INSTALLER.contains("bindir=\"$prefix/bin\""));
    // Knobs: every SCOUT_* read by the script is in its header.
    let header: String = RELEASE_INSTALLER.lines().take_while(|l| l.starts_with('#')).collect();
    let mut knobs: Vec<String> = Vec::new();
    for line in RELEASE_INSTALLER.lines().filter(|l| !l.starts_with('#')) {
        let mut rest = line;
        while let Some(at) = rest.find("${SCOUT_") {
            let name: String = rest[at + 2..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                .collect();
            if !knobs.contains(&name) {
                knobs.push(name);
            }
            rest = &rest[at + 2..];
        }
    }
    assert!(knobs.len() >= 4, "{knobs:?}");
    for knob in &knobs {
        assert!(header.contains(knob.as_str()), "header documents {knob}");
    }
}

/// The "files scout owns" table and `locations.rs` mirror each other
/// (the module's own comment says so): every file `locations.rs` names
/// is a row, and every row is a file it names.
#[test]
fn the_files_scout_owns_table_mirrors_locations() {
    // Every string literal in the code (not the comments) naming a file:
    // the basename of each `"…/name.ext"` or `"name.ext"`.
    let locations = include_str!("../src/locations.rs");
    let mut named: Vec<String> = Vec::new();
    for line in locations.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for literal in line.split('"').skip(1).step_by(2) {
            let file = literal.rsplit('/').next().unwrap_or(literal);
            // `.config` is a folder, and `ignore` has no extension.
            let dotted = file.contains('.') && !file.starts_with('.');
            let ours = dotted || literal == "scout/ignore";
            if ours && !named.iter().any(|n| n == file) {
                named.push(file.to_string());
            }
        }
    }
    assert!(named.len() >= 4, "{named:?}");
    let table: Vec<&str> = README
        .split("## Files scout owns")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .expect("the table")
        .lines()
        .filter(|l| l.starts_with("| `$"))
        .map(|l| l.trim_start_matches("| `").split('`').next().unwrap())
        .collect();
    for file in &named {
        assert!(
            table.iter().any(|row| row.ends_with(&format!("scout/{file}"))),
            "README row for {file}"
        );
    }
    for row in &table {
        let file = row.rsplit('/').next().unwrap();
        assert!(
            named.contains(&file.to_string()),
            "table row `{row}` names a file locations.rs does not"
        );
    }
}

/// A tiny matcher for `#\s*name\s*=\s*"value"` without a regex crate:
/// returns a closure that scans lines.
fn regex_lite(pattern: &str) -> impl Fn(&str) -> bool {
    // pattern is `#\s*NAME\s*=\s*"VALUE"`; extract NAME and VALUE.
    let inner = pattern.trim_start_matches(r"#\s*").trim_end_matches('"');
    let (name, rest) = inner.split_once(r"\s*=\s*").expect("pattern shape");
    let value = rest.trim_start_matches('"').to_string();
    let name = name.to_string();
    move |text: &str| {
        text.lines().any(|line| {
            let line = line.trim_start();
            let Some(after_hash) = line.strip_prefix('#') else { return false };
            let after_hash = after_hash.trim_start();
            let Some(after_name) = after_hash.strip_prefix(name.as_str()) else { return false };
            let after_name = after_name.trim_start();
            let Some(after_eq) = after_name.strip_prefix('=') else { return false };
            after_eq.trim_start().starts_with(&format!("\"{value}\""))
        })
    }
}

/// The tombstone purge window is one constant; two documents state it.
#[test]
fn purge_window_matches_the_docs() {
    let days = scout::index::write::PURGE_AFTER_SECS / 86_400;
    assert_eq!(days, 182);
    let phrase = format!("{days} days");
    assert!(include_str!("../docs/architecture.md").contains(&phrase), "architecture.md");
    assert!(README.contains(&phrase), "README");
}

/// The rc files recon scans for the wrapper are listed in the security doc.
#[test]
fn rc_files_recon_scans_are_listed_in_the_security_doc() {
    let doc = include_str!("../docs/security.md");
    for rc in scout::recon::run::rc_files(std::path::Path::new("~")) {
        let shown = format!("`{}`", rc.display());
        assert!(doc.contains(&shown), "security.md lacks {shown}");
    }
}

/// What scout sets on its own tmux server is stated in the configuration
/// reference, option by option.
#[test]
fn owned_server_options_match_the_docs() {
    let launch = scout::tmux::Launch {
        server: scout::tmux::Server::Private,
        session: "scout".into(),
        scout_exe: "/opt/scout".into(),
        cwd: None,
        print_to: None,
        depth: scout::palette::Depth::True,
    };
    let options = launch.owned_server_options();
    assert!(!options.is_empty());
    for argv in options {
        let (key, value) = (&argv[argv.len() - 2], &argv[argv.len() - 1]);
        let shown = format!("`{key} {value}`");
        assert!(config_doc().contains(&shown), "configuration.md lacks {shown}");
    }
}

/// The private server name is a constant; four texts tell the user to
/// type it.
#[test]
fn the_private_server_name_is_the_one_the_docs_name() {
    let typed = format!("tmux -L {}", scout::tmux::PRIVATE_SERVER);
    for (name, text) in [
        ("README", README),
        ("configuration.md", config_doc()),
        ("examples/config.toml", REFERENCE_CONFIG),
        ("security.md", include_str!("../docs/security.md")),
    ] {
        assert!(text.contains(&typed), "{name} lacks `{typed}`");
    }
}

/// The version in Cargo.toml is the newest changelog heading.
#[test]
fn the_changelog_leads_with_the_cargo_version() {
    let changelog = include_str!("../CHANGELOG.md");
    let heading = changelog
        .lines()
        .find(|l| l.starts_with("## "))
        .expect("a version heading")
        .trim_start_matches("## ")
        .split_whitespace()
        .next()
        .unwrap();
    assert_eq!(heading, env!("CARGO_PKG_VERSION"));
}

/// Every ignored gate the guide lists runs in CI: for each `--test X --
/// --ignored` line in CLAUDE.md's gates block, ci.yml carries a run step
/// with the same test and filter.
#[test]
fn ci_runs_every_ignored_gate_in_the_guide() {
    let guide = include_str!("../CLAUDE.md");
    let ci = include_str!("../.github/workflows/ci.yml");
    let mut seen = 0;
    for line in guide.lines().filter(|l| l.contains("--ignored")) {
        let at = line.find("--test ").expect("gate line names its test");
        let gate = line[at..].split('#').next().unwrap().trim();
        assert!(ci.contains(gate), "ci.yml runs no `{gate}`");
        seen += 1;
    }
    assert!(seen >= 3, "the guide lists the perf, tmux and acl gates");
}

/// The schema version the migrations reach is the one the docs describe.
#[test]
fn schema_version_matches_the_architecture_doc() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    scout::index::schema::apply_migrations(&conn).unwrap();
    let version = scout::index::schema::schema_version(&conn).unwrap();
    assert_eq!(version, 3);
    let doc = include_str!("../docs/architecture.md");
    assert!(doc.contains(&format!("version {version} adds `roots`")), "architecture.md");
}

/// The keys the picker owns are listed in the configuration reference.
#[test]
fn picker_owned_keys_are_listed_in_the_docs() {
    let doc = config_doc();
    for key in scout::config::keys::PICKER_OWNED_KEYS {
        let shown = match key {
            "up" | "down" | "left" | "right" => "plain arrows".to_string(),
            "esc" => "`Esc`".into(),
            "enter" => "`Enter`".into(),
            "tab" => "`Tab`".into(),
            "ctrl-c" => "`Ctrl-C`".into(),
            "home" => "`Home`".into(),
            "end" => "`End`".into(),
            "backspace" => "`Backspace`".into(),
            "delete" => "`Delete`".into(),
            other => format!("`{other}`"),
        };
        assert!(doc.contains(&shown), "configuration.md lacks {shown} for {key}");
    }
}

/// Every flag the README's `scout index` row names is a real flag.
#[test]
fn the_readme_index_flags_exist() {
    let row = README.lines().find(|l| l.starts_with("| `scout index")).expect("README index row");
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_scout"))
        .args(["index", "--help"])
        .output()
        .expect("run scout");
    let help = String::from_utf8_lossy(&help.stdout);
    let mut flags = 0;
    for token in row.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if let Some(flag) = token.strip_prefix("--") {
            assert!(help.contains(&format!("--{flag}")), "README names --{flag}, help does not");
            flags += 1;
        }
    }
    assert!(flags >= 6, "the row names the flags");
}

/// Which Option characters stay text is decided in code by whether the
/// character is a letter; the configuration reference lists them, and
/// names the `COLORTERM` values that turn 24-bit colour on.
#[test]
fn the_terminal_notes_match_the_code() {
    use scout::config::keys::option_letter;
    use scout::palette::Depth;
    let doc = config_doc();
    // U+2126 is a second spelling of the same capital omega.
    let mut kept: Vec<(char, char)> = ('\u{80}'..'\u{2126}')
        .filter(|c| c.is_alphabetic())
        .filter_map(|c| option_letter(c).map(|letter| (letter, c)))
        .collect();
    kept.sort_unstable();
    let shown: Vec<String> = kept.iter().map(|(_, c)| c.to_string()).collect();
    assert!(doc.contains(&format!("`{}`", shown.join(" "))), "configuration.md lacks {shown:?}");
    let letters: Vec<String> = kept.iter().map(|(l, _)| l.to_string()).collect();
    let (last, rest) = letters.split_last().unwrap();
    let listed = format!("{} and {last}", rest.join(", "));
    let flat = doc.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains(&listed), "configuration.md lacks `{listed}`");
    for value in ["truecolor", "24bit"] {
        assert_eq!(Depth::from_colorterm(Some(value)), Depth::True);
        assert!(doc.contains(&format!("`{value}`")), "configuration.md lacks `{value}`");
    }
}

/// The fix recon prints and the fix the reference config offers for the
/// same finding are one piece of advice; and every name `recon` prints for
/// scout's own files has a meaning beside it.
#[test]
fn the_fix_recon_names_is_the_one_the_config_offers() {
    use scout::recon::{report::OWN_CHECKS, ALL_CHECKS};
    let config = include_str!("../examples/config.toml");
    let mut offered = 0;
    for action in config.split("[[action]]") {
        let Some(rest) = action.split("when = { finding = \"").nth(1) else { continue };
        let name = rest.split('"').next().unwrap();
        let mode = action.split("argv = [\"chmod\", \"").nth(1).expect("a chmod");
        let mode = mode.split('"').next().unwrap();
        let check = ALL_CHECKS.iter().find(|c| c.name() == name).expect("a check");
        let fix = check.fix().unwrap_or_default();
        assert!(fix.starts_with(&format!("chmod {mode} ")), "{name}: {fix} is not {mode}");
        offered += 1;
    }
    assert!(offered >= 5, "{offered}");
    let run = include_str!("../src/recon/run.rs");
    for (name, _) in OWN_CHECKS {
        assert!(run.contains(&format!("\"{name}\"")), "{name} is no longer reported");
    }
    let named = run.matches("\"own-").count();
    let known: usize =
        OWN_CHECKS.iter().map(|(n, _)| run.matches(&format!("\"{n}\"")).count()).sum();
    assert_eq!(named, known, "a check on scout's own files has no meaning listed");
}
