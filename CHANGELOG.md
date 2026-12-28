# Changelog

## 0.4.9

### Added
- Type a path to look into a folder: a search that starts with `/` or `~/`
  shows what is directly inside, straight from the disk, indexed or not and
  hidden entries included. Typing on narrows by name, `Right` goes into the
  selected folder, and a long folder scrolls. Every action works there. A
  path that names no folder searches the index as before.
- An ignore file, `~/.config/scout/ignore`, says what the index leaves out
  in every tree, in the syntax of `.gitignore`. Both installers put one in
  place that names `.git`, caches, `node_modules`, virtual environments and
  trash, and never touch yours. `scout doctor` names the rules in force.

### Changed
- `scout recon` answers first: how much to fix, how much is minor, then one
  entry per kind of finding with a few paths and the fix. Thousands of
  paths with the same minor fact are one line. `--full` lists every path,
  as before; `--check NAME` shows one kind.
- `scout doctor` starts with a verdict and shows what matters or is wrong;
  `--full` prints everything it checked, for a bug report.
- `scout index` reports in one sentence, and mentions findings only when
  they are high or critical.
- Commands no longer print log lines around their answer.
  `SCOUT_LOG=info` brings them back.
- Help is one line per command and option with `-h`; `--help` says more.
- The `tsv` formats and the exit codes are the same.
- Without an ignore file the same rules apply, so the next `scout index`
  drops those folders from a tree walked with `--hidden`, and
  `node_modules` and the like from any tree. An empty ignore file brings
  them back.
- In a folder, `{query}` is the name typed after the last slash.

## 0.4.8

### Added
- Both installers offer a ready-made config when you have none: they list
  what it does and, if you say yes, create the folder and the file. `y`
  takes a starter set, `f` everything. `SCOUT_CONFIG` answers ahead. An
  existing config is never touched, and scout still asks before trusting.
- With the action pane open, the bottom line says what the highlighted
  action does.

### Changed
- The reference config's actions have names that say what they do: `go` is
  `go-to-folder`, `leave` is `quit-to-folder`, `edit-here` is
  `edit-folder`, `root` is `go-to-repo-root`, `ls` is `list-folder`,
  `status`, `log` and `diff` are `git-status`, `git-log` and `git-diff`,
  `grep` is `search-in-files`, `files` is `find-files`, and the recon fixes
  say what they stop. Keys are the same. Your own config keeps its names
  until you copy the new file over it.
- The reference config falls back to `vi`, which every system has, when
  `$EDITOR` is not set. It was `micro`.

### Fixed
- The reference config's `go-to-repo-root` works from anywhere in a
  repository. It was offered only on the top folder itself.

## 0.4.7

### Added
- macOS releases, Apple Silicon and Intel (macOS 11 or later).
  `install-release.sh` picks the build for the machine, and on a Mac adds
  the shell integration to `~/.zshrc` (for a bash user, the login file
  bash reads) together with the PATH entry macOS does not have.
- CI runs the suite and the release build on macOS.
- Recon looks for the shell integration in `~/.bash_login` too.

### Security
- The shell attestation also covers bash's long options with one dash
  (`bash -login -c`), `env --split`, restricted and versioned shells
  (`rbash`, `bash-5.2`), and fish's `--command` and `-C`.
- Recon follows the rc file's `source` line to the shell wrapper, so one in
  a source checkout is judged too. It never was, despite the docs.

### Fixed
- A key pressed at the moment the picker is resized acts at once. It could
  wait, unseen, until the next key; opening a pane was enough to cause it.
- A finding prompt ends when a re-index finishes. It used to lose its text
  and still take the next `a` as consent.
- `install-release.sh` no longer deletes the rest of an rc file whose scout
  block has lost its end line; it keeps a copy before rewriting one, stops
  when interrupted, does nothing if its download is cut short, and leaves
  a block edited by hand alone.
- `install.sh` installs what it just built when `CARGO_TARGET_DIR` is set.
- The footer no longer offers a leader key that an action has taken.

## 0.4.6

### Security
- The `unsafe_shell_template` attestation is asked for in every spelling of
  a shell's command text: `-lc`, options before or after `-c`, a shell
  behind `env`, `sudo` or another program, and `env -S`. Only the bare
  `sh -c` was recognised before. **A config that used one of these with a
  placeholder in the text now refuses to load until the action is
  attested**, or the placeholder is passed as `"$1"`.

### Added
- `[scout] option_letters = true` reads the letters a Mac types for Option
  (`å`, `ß`, `ø`) as alt chords, for someone who never types them.

### Fixed
- The prompt on a row with a high-severity finding lasts for one key. It
  used to survive typing, so a later `a` in a search ran the held action.

## 0.4.5

Keys that work on a terminal that does not send Alt.

### Added
- The leader, `ctrl-g`: press it, then a key, and scout reads alt plus
  that key. It needs nothing from the terminal, works in both modes, and
  on scout's own tmux server works from every pane (twice sends `ctrl-g`
  through). `[keys] leader` moves it.
- The symbols a Mac types for Option plus a letter (`≈` for x, `∑` for w)
  are read as the alt chord. Characters that are letters in some language
  (`ß`, `ç`, `ø`) stay text, and the footer names the leader.
- A one-shot action whose command lands on a terminal says that this shell
  has not loaded scout's shell function, instead of just printing it.

### Changed
- An alt chord nothing binds says so in the footer; it used to type its
  letter into the search.
- Pasted text is only ever text: a newline in it no longer presses Enter.
- 24-bit colour codes are sent only to a terminal that announces them
  (`COLORTERM`); any other gets chosen stand-ins from the 256-colour
  table. A session tells tmux what the terminal announced.
- The outer frame carries the mode's colour, gold or burgundy, as the
  README already said.
- The key test in `?` is on the overlay's edge, where a short window
  cannot clip it.

### Security
- SQLite 3 update through `rusqlite` 0.41 (RUSTSEC-2026-0459), `rustix`
  1.1.6 (RUSTSEC-2026-0486), and four yanked crates replaced.

## 0.4.4

One command installs and updates.

### Added
- `install-release.sh`: one command fetches the latest (or a named)
  musl release, checks it against the published checksum, refuses a
  tarball missing a file or reporting another version, installs the
  binary to `$PREFIX/bin` and the snippet and reference config to
  `$PREFIX/share/scout-dist`, and adds the shell integration once; the
  same command updates. Never writes a config. Tested against a fake
  release. `scout recon` checks the wrapper there too.

## 0.4.3

A session gets its own actions.

### Added
- `when = { mode = "session" | "one-shot" }`: an action offered only in
  a session, or only in a one-shot `scout`. Two actions may share a name,
  a chord or `enter` when their modes are disjoint. `scout doctor` counts
  each mode's actions. Enters the trust hash; a config without the key
  hashes as before.
- A `spawn` step with `pane` may have an empty `argv`: the pane is a
  shell at `cwd`. `{dir}`: the selection when it is a directory, else its
  parent.
- The reference config pairs every navigation, editing, git, search and
  plumbing action with a session version on the same key: Enter opens a
  shell pane at the selection, `alt-r` one at the repository root,
  `alt-k` lists there, the git views and searches run and return, the
  editor runs here (`alt-e`) or in a pane (`edit-here`), and `leave`
  (`alt-c`) is the one action that ends the session with a `cd`. The
  trust prompt appears once after copying it.

### Changed
- `sh -c` needs `unsafe_shell_template` only when a placeholder is inside
  the `-c` text. `sh -c '… "$1"' sh {path}` passes it as a positional
  parameter and loads without attestation; the parameters themselves
  are held to the single-slot rule like any other argv element.
- A `[keys]` entry clashes only with a chord a session can offer;
  `scout doctor` checks Enter for each mode and reports what each run
  offers.

## 0.4.2

A hardening release from an independent review of everything since
0.3.0, plus a palette.

### Added
- A palette: gold frame for a one-shot `scout`, burgundy for a session,
  mocha lines, ivory selected row, sea green matches; on scout's own tmux
  server the status bar is sea green, pane borders mocha, the active
  border burgundy, the current window gold. One source for both.
- `scout index` refuses a path that is missing, relative or not a
  directory; a remembered tree whose directory is gone is reported as
  not present and leaves the previous index serving; walk flags need a
  path.
- `?` names keys in every mode; `[keys]` warns when an explicit entry
  takes another operation's default.
- CI runs the tmux story; ten facts that live in code and docs have
  parity guards.

### Fixed
- A directory named like tmux format syntax (`x #(cmd)`) could run
  `cmd` when a pane opened at it: every `-c` value is escaped.
- An interrupted re-walk hid the rows it had touched until the next
  completed walk, and its generation number could be reused.
- Forgetting a tree, or a walk tombstoning a path, left their findings in
  every report.
- Re-attach failed when a window in the session was named `scout`; two
  launchers racing on a cold server left one in-process.
- An index with rows but no completed root read as ready and served
  nothing; a scoped `scout recon <path>` reset the `--since-last` clock.
- `pane-run` now uses the sanitised PATH, receives `env` bindings, and
  strips what it prints; symlinked rc files are followed; the re-index
  writer opens without running recovery on the live index; detached
  children are reaped; every way out of a launched picker unbinds its
  keys, withdraws the handed-over file and detaches.

## 0.4.1

### Added
- `[keys] focus-picker` (default `alt-h`) focuses the picker from any
  pane; `[keys] kill-pane` (default `alt-q`) closes the pane you press
  it in and refuses the picker's. On scout's own tmux server the focus
  keys, `zoom`, `focus-picker` and `kill-pane` are installed as tmux
  bindings while the picker runs, so one set of keys works everywhere.

### Fixed
- The tmux client scout execs is told the terminal takes UTF-8 (`tmux -u`),
  so a shell with no UTF-8 locale no longer gets `_` for the picker's
  corners.
- The `?` overlay describes a key it cannot name by what arrived, so a
  terminal that sends Alt+letter as an 8-bit character is diagnosed on
  the spot.

## 0.4.0

### Added
- A session brings its own panes: `scout -s` outside tmux, with tmux
  installed, starts a tmux session on scout's own server (`tmux -L
  scout`, your `~/.tmux.conf` still read) and runs the picker inside it;
  an exit action or Esc detaches and returns your shell; the next
  `scout -s` re-attaches with a fresh picker and hands over its own
  return file. `[scout] tmux = "auto" | "never" | "require"`,
  `tmux_session`, `tmux_server = "private" | "shared"`; `--no-tmux` for
  one run. Scout never kills a session or a server.
- The index holds many trees: `scout index <path>` adds one, `scout
  index` alone walks every tree again the way it was walked (flags are
  remembered per tree; `--no-hidden`, `--no-follow`, `--recon` undo
  them), a tree inside another is refused, `--forget` drops one. `ctrl-r`
  in a session re-walks every tree.
- Credential files are examined on every walk even when hidden entries
  are not indexed or git ignores them; such rows never reach the picker.
- `scout recon --since-last`: only findings first seen after the previous
  run; exit 1 when one reaches `--fail-on`.
- Recon finds the shell wrapper in your rc files by the installer's
  marker line and flags an rc file others can edit.
- The `?` overlay names every key pressed while it is open.
- The search caret moves by grapheme cluster.
- CI runs the ACL positive case with `setfacl`, and the tmux story test.

### Changed
- The cheap recon checks run on every walk; `--no-recon` opts a tree
  out and `--recon` opts it back in (both remembered per tree).
- Index schema 3 (`roots`, `paths.root_id`, `paths.candidate`;
  `run_state.last_root` dropped). A 0.3 index migrates on open: its one
  tree becomes the first root.
- The shell wrapper is unchanged; under tmux `command scout` returns
  when the client detaches, always with code 0, and the returned file is
  the whole contract. The installer's suggested rc line is now a marked
  block.
- Print sinks are opened without following symlinks.

## 0.3.0

A rebuild in place: same tool, new history (the prior history through
0.2.1 is on the branch `legacy/v0.2` and under its tags), reorganised
codebase, two new capabilities.

### Added
- `scout recon`: reports who else can edit the indexed paths and what is
  exposed by its permissions (ownership, modes, setuid/setgid, credential
  files, symlink escapes, ACL presence, changed entry points, scout's own
  files), grouped by severity, human or `--format tsv`, exit 1 on
  unaccepted findings at or above `--fail-on`. Findings are stored in the
  index; `scout recon accept` records an exception that lapses when the
  fact changes; `scout recon baseline` records a project's entry points;
  `scout index --recon` runs the cheap checks during the walk. The picker
  marks flagged rows and asks before running an action on one. Fix actions
  ship in the reference config, gated on the finding; recon never repairs.
- Conditional actions: `when = { kind, marker, ext, glob, finding }`; the
  action pane shows only what applies and a chord to an inapplicable
  action says why.
- Session mode: `scout --session` / `-s` / `[scout] session = true` keeps
  the picker open across actions; in-process children own the terminal
  and scout pauses after them (`pause = false` to skip); `ctrl-r`
  re-indexes the last tree without leaving; exit actions are marked.
- tmux: `pane = "split-right" | "split-down" | "new-window"` on a spawn
  step, and a `[keys]` table binding `split-right`, `split-down`,
  `new-window`, `focus-*`, `close-pane`, `zoom`, `reindex` to keys of your
  choice, translated to tmux underneath and argv-only.
- Reference config: per-ecosystem sections (Rust, Node, Python, Go, Make,
  just) gated by marker files, plus recon fixes.
- `scout doctor`-style discipline for recon; `--print-to` for the wrapper.

### Changed
- Config schema is 2; a `schema_version = 1` file is refused with a note
  on what to change. The trust hash format is v2, so every user
  re-approves their config once.
- The shell wrapper reads the printed command from a temporary file
  (`--print-to`) instead of capturing stdout, so programs started from a
  session keep their stdout. The eval allowlist is unchanged.
- The index tombstones paths a completed walk did not see (the mechanism
  the documentation had described) and purges tombstones after 182 days.
- The one-credit-per-path-per-ten-seconds rule lives in the row, so it
  holds across processes and sessions.
- The codebase is a library with a thin binary, domain modules with stated
  scope, one error type, and a `platform` module holding every OS-specific
  line; tests are organised by module. `--help` text no longer cites
  internal decision numbers.

### Fixed
- The trust store was briefly wider than 0600 between creation and chmod.
- The 100k-path performance gate is now run by CI (its own release-profile
  job) rather than only documented.

## 0.2.1 and earlier

See the `legacy/v0.2` branch.
