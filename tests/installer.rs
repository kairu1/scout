//! The release installer, driven against a fake release served from a
//! `file://` base: the same command installs, updates in place, rewrites
//! a stale rc block, and refuses a bad checksum, a mis-versioned or
//! incomplete tarball, and a missing release. Then `scout recon`, run
//! from the installed layout, sees the installed wrapper. Needs `curl`
//! (with the file protocol), `tar` and `sha256sum` or `shasum` on PATH, the
//! installer's own requirements; skipped otherwise.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn curl_reads_files() -> bool {
    Command::new("curl")
        .args(["-fsSL", concat!("file://", env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// A private HOME, PREFIX, rc file and release directory, removed on
/// drop so a failed assertion leaves no tarball behind.
struct Sandbox {
    dir: PathBuf,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let dir =
            std::env::temp_dir().join(format!("scout-installer-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["home", "prefix", "dist", "tree/alpha"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        Sandbox { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// The five-member tarball the release workflow produces, at
    /// `dist/v<version>/`, with `payload` as the `scout` member. A
    /// `skip` member is left out to fake a broken release.
    fn release(&self, version: &str, payload: Payload, skip: Option<&str>) -> String {
        self.release_for(target(), version, payload, skip)
    }

    fn release_for(
        &self,
        target: &str,
        version: &str,
        payload: Payload,
        skip: Option<&str>,
    ) -> String {
        let name = format!("scout-{version}-{target}");
        let release = self.path("dist").join(format!("v{version}"));
        let stage = release.join(&name);
        fs::create_dir_all(&stage).unwrap();
        match payload {
            Payload::RealBinary => {
                fs::copy(env!("CARGO_BIN_EXE_scout"), stage.join("scout")).unwrap();
            }
            Payload::Reports(v) => {
                fs::write(stage.join("scout"), format!("#!/bin/sh\necho scout {v}\n")).unwrap();
                fs::set_permissions(stage.join("scout"), fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (member, src) in [
            ("scout.bash", root.join("shell/scout.bash")),
            ("config.toml", root.join("examples/config.toml")),
            ("ignore", root.join("examples/ignore")),
            ("README.md", root.join("README.md")),
        ] {
            if skip != Some(member) {
                fs::copy(src, stage.join(member)).unwrap();
            }
        }
        assert!(Command::new("tar")
            .current_dir(&release)
            .args(["czf", &format!("{name}.tar.gz"), &name])
            .status()
            .unwrap()
            .success());
        let (tool, args) = checksum_tool().expect("checked by the caller");
        let sum = Command::new(tool)
            .args(args)
            .current_dir(&release)
            .arg(format!("{name}.tar.gz"))
            .output()
            .unwrap();
        fs::write(release.join(format!("{name}.tar.gz.sha256")), sum.stdout).unwrap();
        fs::remove_dir_all(&stage).unwrap();
        name
    }

    fn run(&self, version: &str) -> Output {
        Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install-release.sh"))
            .arg(version)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.path("home"))
            .env("PREFIX", self.path("prefix"))
            .env("SCOUT_RC", self.path("home/.bashrc"))
            .env("SCOUT_RELEASE_BASE", format!("file://{}", self.path("dist").display()))
            .env("XDG_CONFIG_HOME", self.path("home/.config"))
            .output()
            .unwrap()
    }

    /// Run the installer as another machine would: a `uname` first on
    /// PATH answers for it, and the script picks its own rc file.
    fn run_as(&self, os: &str, arch: &str, shell: &str, version: &str) -> Output {
        self.command_as(os, arch, shell, version).output().unwrap()
    }

    fn command_as(&self, os: &str, arch: &str, shell: &str, version: &str) -> Command {
        let shims = self.path("shims");
        fs::create_dir_all(&shims).unwrap();
        let uname = shims.join("uname");
        fs::write(&uname, format!("#!/bin/sh\n[ \"$1\" = -m ] && echo {arch} || echo {os}\n"))
            .unwrap();
        fs::set_permissions(&uname, fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new("sh");
        command
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install-release.sh"))
            .arg(version)
            .env_clear()
            .env("PATH", format!("{}:{path}", shims.display()))
            .env("HOME", self.path("home"))
            .env("PREFIX", self.path("prefix"))
            .env("SHELL", shell)
            .env("SCOUT_RELEASE_BASE", format!("file://{}", self.path("dist").display()));
        command
    }

    fn rc(&self) -> String {
        fs::read_to_string(self.path("home/.bashrc")).unwrap()
    }

    fn bin(&self) -> Vec<u8> {
        fs::read(self.path("prefix/bin/scout")).unwrap()
    }
}

enum Payload {
    RealBinary,
    /// A shell script that answers `--version` with this version.
    Reports(&'static str),
}

fn target() -> &'static str {
    match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
        (true, true) => "aarch64-apple-darwin",
        (true, false) => "x86_64-apple-darwin",
        (false, true) => "aarch64-unknown-linux-musl",
        (false, false) => "x86_64-unknown-linux-musl",
    }
}

/// The tool that writes a checksum file, as the release workflows do.
fn checksum_tool() -> Option<(&'static str, &'static [&'static str])> {
    if have("sha256sum") {
        Some(("sha256sum", &[]))
    } else if have("shasum") {
        Some(("shasum", &["-a", "256"]))
    } else {
        None
    }
}

fn can_run() -> bool {
    let ok = have("curl") && have("tar") && checksum_tool().is_some() && curl_reads_files();
    if !ok {
        assert!(std::env::var_os("CI").is_none(), "CI must run this test, not skip it");
        eprintln!("curl (with file://), tar or a sha256 tool missing; skipping");
    }
    ok
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn installs_updates_in_place_and_refuses_what_it_cannot_trust() {
    if !can_run() {
        return;
    }
    let sb = Sandbox::new("local");
    let marker = scout::recon::checks::WRAPPER_MARKER;
    let end = scout::recon::checks::WRAPPER_MARKER_END;
    let wrapper = sb.path("prefix/share/scout-dist/scout.bash");
    let source_line = format!("source \"{}\"", wrapper.display());

    // 1. First install of a payload that reports 9.9.9: binary, snippet,
    //    reference config at their modes; the rc block once, quoted;
    //    nothing in the config chain; scout's own data dir untouched.
    let name = sb.release("9.9.9", Payload::Reports("9.9.9"), None);
    let out = sb.run("9.9.9");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(mode(&sb.path("prefix/bin/scout")), 0o755);
    assert_eq!(mode(&wrapper), 0o644);
    assert_eq!(mode(&sb.path("prefix/share/scout-dist/config.toml")), 0o644);
    assert!(!sb.path("prefix/share/scout").exists(), "the data dir is not the installer's");
    assert!(!sb.path("home/.config/scout/config.toml").exists(), "never writes a config");
    let rc = sb.rc();
    assert_eq!(rc.matches(marker).count(), 1, "{rc}");
    assert_eq!(rc.matches(end).count(), 1, "{rc}");
    assert!(rc.contains(&source_line), "{rc}");
    let t = text(&out);
    assert!(t.contains("installed: scout 9.9.9"), "{t}");
    assert!(t.contains("no config at"), "{t}");
    assert!(!sb.path("dist/v9.9.9").join(&name).exists());

    let ignore = sb.path("home/.config/scout/ignore");
    assert_eq!(fs::read_to_string(&ignore).unwrap(), scout::index::ignored::BUILT_IN);
    assert_eq!(mode(&ignore), 0o600);
    assert_eq!(mode(ignore.parent().unwrap()), 0o700);

    // 2. The same version again: nothing to say about the rc.
    let out = sb.run("9.9.9");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("already in"), "{}", text(&out));
    assert_eq!(sb.rc().matches(marker).count(), 1);

    // 3. Update to the real binary, whose version is this crate's: the
    //    `updated:` line, and the binary runs from where it landed.
    let version = env!("CARGO_PKG_VERSION");
    sb.release(version, Payload::RealBinary, None);
    let out = sb.run(version);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains(&format!("updated: scout 9.9.9 -> scout {version}")),
        "{}",
        text(&out)
    );
    let real = sb.bin();

    // 4. An rc block that sources an older location is rewritten as one
    //    unit: still one block, now pointing here, everything else kept.
    fs::write(
        sb.path("home/.bashrc"),
        format!("export X=1\n\n{marker}\nsource /opt/old/shell/scout.bash\n{end}\nexport Y=2\n"),
    )
    .unwrap();
    let old_rc = sb.rc();
    let out = sb.run(version);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("updated in"), "{}", text(&out));
    let rc = sb.rc();
    assert_eq!(rc.matches(marker).count(), 1, "{rc}");
    assert!(rc.contains(&source_line) && !rc.contains("/opt/old/"), "{rc}");
    assert!(rc.contains("export X=1") && rc.contains("export Y=2"), "{rc}");
    let backup = fs::read_to_string(sb.path("home/.bashrc.before-scout")).unwrap();
    assert_eq!(backup, old_rc, "the file as it was is kept");

    // 4a. A block without its end line: where it stops is a guess, and a
    //     wrong one deletes the rest of the file. Left alone, and said so.
    let damaged = format!("{marker}\nsource /opt/old/shell/scout.bash\nexport KEEP=1\n");
    fs::write(sb.path("home/.bashrc"), &damaged).unwrap();
    let out = sb.run(version);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(sb.rc(), damaged);

    // 4b. A block switched off by hand stays off, and is not called set up.
    let off = format!("{marker}\n# {source_line}\n{end}\n");
    fs::write(sb.path("home/.bashrc"), &off).unwrap();
    let out = sb.run(version);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!text(&out).contains("already in"), "{}", text(&out));
    assert_eq!(sb.rc(), off);

    // 5. A tarball that does not match its checksum installs nothing.
    let real_name = format!("scout-{version}-{}", target());
    let sums =
        sb.path("dist").join(format!("v{version}")).join(format!("{real_name}.tar.gz.sha256"));
    let good = fs::read_to_string(&sums).unwrap();
    let flipped = if good.starts_with('0') { "1" } else { "0" };
    fs::write(&sums, format!("{flipped}{}", &good[1..])).unwrap();
    let out = sb.run(version);
    assert!(!out.status.success());
    assert!(text(&out).contains("checksum mismatch"), "{}", text(&out));
    assert_eq!(sb.bin(), real, "binary untouched");
    fs::write(&sums, good).unwrap();

    // 6. A release that does not exist fails before touching anything.
    let out = sb.run("0.0.0");
    assert!(!out.status.success());
    assert!(text(&out).contains("download failed"), "{}", text(&out));

    // 7. A payload reporting another version than the tag: refused,
    //    nothing installed.
    sb.release("8.8.8", Payload::Reports("7.7.7"), None);
    let out = sb.run("8.8.8");
    assert!(!out.status.success());
    assert!(text(&out).contains("reports 'scout 7.7.7', not 'scout 8.8.8'"), "{}", text(&out));
    assert_eq!(sb.bin(), real, "binary untouched");

    // 8. A tarball missing a member: refused before the first install.
    sb.release("6.6.6", Payload::Reports("6.6.6"), Some("config.toml"));
    let out = sb.run("6.6.6");
    assert!(!out.status.success());
    assert!(text(&out).contains("no regular file config.toml"), "{}", text(&out));
    assert_eq!(sb.bin(), real, "binary untouched");

    // 9. A version argument that is not a tag never reaches a URL.
    let out = sb.run("../x");
    assert!(!out.status.success());
    assert!(text(&out).contains("not a release tag"), "{}", text(&out));

    // 10. Recon, run from the installed layout, sees the installed
    //     wrapper: widen it and the finding names it.
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o666)).unwrap();
    let scout = |args: &[&str]| {
        Command::new(sb.path("prefix/bin/scout"))
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", sb.path("home"))
            .env("XDG_CONFIG_HOME", sb.path("home/.config"))
            .env("XDG_DATA_HOME", sb.path("home/.local/share"))
            .env("XDG_STATE_HOME", sb.path("home/.local/state"))
            .output()
            .unwrap()
    };
    let out = scout(&["index", sb.path("tree").to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out));
    let out = scout(&["recon", "--format", "tsv"]);
    let report = text(&out);
    assert!(
        report.contains("own-wrapper-writable"),
        "recon must see the installed wrapper:\n{report}"
    );
    assert!(report.contains("scout-dist/scout.bash"), "{report}");
    assert!(
        !report.contains("own-state-mode"),
        "the install must not widen scout's own dirs:\n{report}"
    );
}

/// The config question, answered ahead by `SCOUT_CONFIG`: the starter and
/// full sets land private and unapproved, a config that is already there
/// is never touched, and the line offered for later works as printed.
#[test]
fn a_ready_made_config_is_written_only_when_chosen_and_never_over_yours() {
    if !can_run() {
        return;
    }
    let shipped = include_str!("../examples/config.toml");
    let sb = Sandbox::new("config");
    sb.release("9.9.9", Payload::Reports("9.9.9"), None);
    let config = sb.path("home/.config/scout/config.toml");
    let install = |choice: &str| {
        let mut command = sb.command_as(
            if cfg!(target_os = "macos") { "Darwin" } else { "Linux" },
            if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" },
            "/bin/bash",
            "9.9.9",
        );
        command.env("SCOUT_CONFIG", choice).output().unwrap()
    };

    let out = install("none");
    assert!(out.status.success(), "{}", text(&out));
    assert!(!config.exists());
    let printed = text(&out);
    let later = printed.lines().find(|l| l.contains("mkdir -p")).expect("the line for later");
    assert!(Command::new("sh").args(["-c", later]).status().unwrap().success(), "{later}");
    assert_eq!(fs::read_to_string(&config).unwrap(), shipped);

    // Yours, whatever is in it, survives every answer.
    fs::write(&config, "mine\n").unwrap();
    let out = install("full");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(fs::read_to_string(&config).unwrap(), "mine\n");

    // A link is not followed, even one that leads nowhere.
    fs::remove_file(&config).unwrap();
    let elsewhere = sb.path("home/elsewhere.toml");
    std::os::unix::fs::symlink(&elsewhere, &config).unwrap();
    assert!(install("full").status.success());
    assert!(!elsewhere.exists());
    fs::remove_dir_all(sb.path("home/.config")).unwrap();

    let out = install("everything");
    assert!(!out.status.success(), "{}", text(&out));
    assert!(!config.exists());

    let out = install("full");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(fs::read_to_string(&config).unwrap(), shipped);
    assert_eq!(mode(&config), 0o600);
    assert_eq!(mode(config.parent().unwrap()), 0o700);
    assert!(!sb.path("home/.local/state").exists(), "approving it stays with scout");

    fs::remove_file(&config).unwrap();
    assert!(install("starter").status.success());
    let starter = fs::read_to_string(&config).unwrap();
    assert!(shipped.starts_with(&starter) && starter.len() < shipped.len());
    assert!(starter.contains("name = \"go-to-folder\""), "{starter}");
    assert!(!starter.contains("name = \"cargo-test\""), "{starter}");
}

/// The ignore file arrives without a question, on an update too, and is
/// written once: yours is never replaced, a link never followed, `none`
/// writes nothing, and a release from before it still installs.
#[test]
fn the_ignore_file_is_put_in_place_once() {
    if !can_run() {
        return;
    }
    let sb = Sandbox::new("ignore");
    sb.release("9.9.8", Payload::Reports("9.9.8"), Some("ignore"));
    sb.release("9.9.9", Payload::Reports("9.9.9"), None);
    let ignore = sb.path("home/.config/scout/ignore");
    let install = |version: &str| {
        let out = sb.run(version);
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };

    install("9.9.8");
    assert!(!ignore.exists(), "that release has none");
    let mut none = sb.command_as(
        if cfg!(target_os = "macos") { "Darwin" } else { "Linux" },
        if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" },
        "/bin/bash",
        "9.9.9",
    );
    assert!(none.env("SCOUT_CONFIG", "none").output().unwrap().status.success());
    assert!(!ignore.exists(), "none means nothing is written");

    install("9.9.9");
    assert_eq!(fs::read_to_string(&ignore).unwrap(), scout::index::ignored::BUILT_IN);
    fs::write(&ignore, "").unwrap();
    assert!(install("9.9.9").contains("left as it is"));
    assert_eq!(fs::read_to_string(&ignore).unwrap(), "", "an emptied file is a choice");

    fs::remove_file(&ignore).unwrap();
    let elsewhere = sb.path("home/elsewhere");
    std::os::unix::fs::symlink(&elsewhere, &ignore).unwrap();
    install("9.9.9");
    assert!(!elsewhere.exists());
}

/// Each machine gets its own tarball, and on a Mac the block goes to the
/// rc file a new terminal reads and puts the binary on PATH, which no
/// macOS shell does for `~/.local/bin`.
#[test]
fn each_machine_gets_its_own_build_and_a_mac_gets_a_working_shell() {
    if !can_run() {
        return;
    }
    let end = scout::recon::checks::WRAPPER_MARKER_END;
    for (os, arch, shell, target, rc_name) in [
        ("Darwin", "arm64", "/bin/zsh", "aarch64-apple-darwin", ".zshrc"),
        ("Darwin", "x86_64", "/bin/bash", "x86_64-apple-darwin", ".bash_profile"),
        ("Linux", "x86_64", "/bin/zsh", "x86_64-unknown-linux-musl", ".bashrc"),
        ("Linux", "aarch64", "/bin/bash", "aarch64-unknown-linux-musl", ".bashrc"),
    ] {
        let sb = Sandbox::new(&format!("{os}-{arch}"));
        sb.release_for(target, "9.9.9", Payload::Reports("9.9.9"), None);
        let out = sb.run_as(os, arch, shell, "9.9.9");
        assert!(out.status.success(), "{os} {arch}: {}", text(&out));
        let rcs: Vec<_> = fs::read_dir(sb.path("home"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != ".config") // the ignore file's
            .collect();
        assert_eq!(rcs, [rc_name], "{os} {arch}: one rc file is touched");
        let rc = sb.path("home").join(rc_name);

        // A shell that reads the rc file finds the binary, or not.
        let found = Command::new("bash")
            .args(["--norc", "--noprofile", "-c", "source \"$0\" && type -P scout"])
            .arg(&rc)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let bin = sb.path("prefix/bin/scout");
        let mac = os == "Darwin";
        assert_eq!(text(&found).trim() == bin.to_str().unwrap(), mac, "{os}: {}", text(&found));
        assert_eq!(text(&out).contains("is not on your PATH"), !mac, "{}", text(&out));

        // An update leaves the block alone; a stale one is rewritten whole.
        let before = fs::read_to_string(&rc).unwrap();
        assert!(sb.run_as(os, arch, shell, "9.9.9").status.success());
        assert_eq!(fs::read_to_string(&rc).unwrap(), before);
        fs::write(&rc, before.replace("scout-dist", "old-place")).unwrap();
        assert!(sb.run_as(os, arch, shell, "9.9.9").status.success());
        let after = fs::read_to_string(&rc).unwrap();
        assert_eq!(after.matches(end).count(), 1, "{after}");
        assert_eq!(after.trim(), before.trim(), "{os}: the rewritten block is the whole block");
    }

    // Bash reads only the first of its login files: an existing one gets
    // the block, and none is created in front of it.
    let sb = Sandbox::new("profile");
    fs::write(sb.path("home/.profile"), "export X=1\n").unwrap();
    sb.release_for("aarch64-apple-darwin", "9.9.9", Payload::Reports("9.9.9"), None);
    let out = sb.run_as("Darwin", "arm64", "/bin/bash", "9.9.9");
    assert!(out.status.success(), "{}", text(&out));
    assert!(!sb.path("home/.bash_profile").exists());
    let profile = fs::read_to_string(sb.path("home/.profile")).unwrap();
    assert!(profile.starts_with("export X=1\n") && profile.contains(end), "{profile}");

    // zsh reads its rc file from ZDOTDIR when that is set.
    let sb = Sandbox::new("zdotdir");
    sb.release_for("aarch64-apple-darwin", "9.9.9", Payload::Reports("9.9.9"), None);
    fs::create_dir_all(sb.path("home/zsh")).unwrap();
    let mut command = sb.command_as("Darwin", "arm64", "/bin/zsh", "9.9.9");
    let out = command.env("ZDOTDIR", sb.path("home/zsh")).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(sb.path("home/zsh/.zshrc").exists() && !sb.path("home/.zshrc").exists());

    // Under Rosetta an Apple Silicon Mac calls itself Intel.
    let sb = Sandbox::new("rosetta");
    sb.release_for("aarch64-apple-darwin", "9.9.9", Payload::Reports("9.9.9"), None);
    let mut command = sb.command_as("Darwin", "x86_64", "/bin/zsh", "9.9.9");
    let sysctl = sb.path("shims/sysctl");
    fs::write(&sysctl, "#!/bin/sh\necho 1\n").unwrap();
    fs::set_permissions(&sysctl, fs::Permissions::from_mode(0o755)).unwrap();
    let out = command.output().unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let sb = Sandbox::new("unknown");
    let out = sb.run_as("FreeBSD", "amd64", "/bin/sh", "9.9.9");
    assert!(!out.status.success());
    assert!(text(&out).contains("no release for this machine (FreeBSD amd64)"), "{}", text(&out));
}

/// `curl | sh` runs whatever arrived. A script cut short anywhere must
/// install nothing rather than half of it.
#[test]
fn a_script_cut_short_does_nothing() {
    if !can_run() {
        return;
    }
    let sb = Sandbox::new("cut");
    sb.release("9.9.9", Payload::Reports("9.9.9"), None);
    let script =
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("install-release.sh")).unwrap();
    let cut_file = sb.path("cut.sh");
    let last_line = script.len() - "main \"$@\"\n".len();
    for at in (1..20).map(|i| script.len() * i / 20).chain([last_line]) {
        fs::write(&cut_file, &script[..at]).unwrap();
        let out = Command::new("sh")
            .arg(&cut_file)
            .arg("9.9.9")
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", sb.path("home"))
            .env("PREFIX", sb.path("prefix"))
            .env("SCOUT_RELEASE_BASE", format!("file://{}", sb.path("dist").display()))
            .output()
            .unwrap();
        let touched = [sb.path("prefix/bin"), sb.path("prefix/share"), sb.path("home/.bashrc")];
        assert!(!touched.iter().any(|p| p.exists()), "cut at {at}: {}", text(&out));
    }
}
