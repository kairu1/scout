#!/usr/bin/env sh
# scout release installer: fetch the release tarball for this machine
# (Linux or macOS, x86_64 or arm64) from GitHub, verify it against the
# checksum published beside it, install the binary and the shell snippet,
# add the shell integration once, put an ignore file (what the index leaves
# out) where you have none, and offer a ready-made config when you have
# none. The same command installs and updates. It writes a config only
# when you choose one, never replaces yours, and never approves it: scout
# itself shows what a config runs and asks, the first time it sees it.
#
#   curl -fsSL https://raw.githubusercontent.com/kairu1/scout/main/install-release.sh | sh
#   curl -fsSL .../install-release.sh | sh -s -- 0.4.7   # a specific version
#   PREFIX=/opt/tools sh install-release.sh              # install to $PREFIX/bin
#
# Environment: PREFIX (default ~/.local; the binary goes to $PREFIX/bin,
# the snippet, reference config and ignore file to $PREFIX/share/scout-dist, apart
# from scout's own data dir), SCOUT_RC (rc file to add the integration
# to; default ~/.bashrc, on macOS ~/.zshrc or, for a bash user,
# the login file bash reads), SCOUT_NO_RC (set to any value: touch no rc
# file), SCOUT_CONFIG (starter, full or none: answers the config question,
# for an install nobody is watching; none also leaves out the ignore
# file), SCOUT_REPO (owner/name), SCOUT_RELEASE_BASE (download base URL,
# for mirrors and tests).
set -eu

fail() { echo "install-release.sh: $*" >&2; exit 1; }

: "${HOME:?install-release.sh: HOME is not set; set it, or pass PREFIX and SCOUT_RC}"
repo="${SCOUT_REPO:-kairu1/scout}"
base="${SCOUT_RELEASE_BASE:-https://github.com/$repo/releases/download}"
prefix="${PREFIX:-$HOME/.local}"
bindir="$prefix/bin"
sharedir="$prefix/share/scout-dist"
# The rc file a new terminal reads. macOS starts zsh, or bash as a login
# shell: that skips ~/.bashrc and reads only the first of three files, so
# creating an earlier one would hide the user's own.
default_rc="$HOME/.bashrc"
if [ "$(uname -s)" = "Darwin" ]; then
    default_rc="${ZDOTDIR:-$HOME}/.zshrc"
    case "${SHELL:-}" in */bash)
        default_rc="$HOME/.bash_profile"
        for f in .bash_profile .bash_login .profile; do
            if [ -e "$HOME/$f" ]; then default_rc="$HOME/$f"; break; fi
        done ;;
    esac
fi
rc="${SCOUT_RC:-$default_rc}"
marker='# >>> scout shell integration >>>'
marker_end='# <<< scout shell integration <<<'

# https only (file:// for mirrors and tests), no downgrade on redirect,
# and a bound on a hung mirror.
fetch() {
    curl -fsSL --proto '=https,file' --proto-redir '=https' --max-redirs 5 --max-time 300 "$@"
}

# >>> config offer (install.sh runs these lines too) >>>
starter_end='# === end of the starter set ==='

# One line per action in a config read from stdin: key, name, what it does.
list_actions() {
    awk '
        function value(line) { sub(/^[a-z]+ = "/, "", line); sub(/"$/, "", line); return line }
        /^name = /        { name = value($0); if (!(name in seen)) { seen[name] = 1; order[++n] = name }
                            if (length(name) > wide) wide = length(name) }
        /^keybinding = /  { key[name] = value($0) }
        /^description = / { if (!(name in what)) what[name] = value($0) }
        END { for (i = 1; i <= n; i++) printf "  %-6s %-" wide "s  %s\n", key[order[i]], order[i], what[order[i]] }'
}

starter_of() { sed "/^$starter_end/,\$d" "$1"; }

# offer_config FILE: with no config anywhere scout looks, show what FILE
# offers and write the choice. Asks only when a person is at the terminal;
# `curl | sh` has the script on stdin, so the answer comes from /dev/tty.
offer_config() {
    full="$1"
    confdir="${XDG_CONFIG_HOME:-$HOME/.config}/scout"
    dest="$confdir/config.toml"
    for f in "$dest" "$HOME/.config/scout/config.toml" /etc/scout/config.toml; do
        if [ -f "$f" ] && [ ! -L "$f" ]; then
            echo "config: yours at $f is left as it is (to compare: $full)"
            return 0
        fi
    done
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        echo "config: $dest is not a regular file, so scout skips it; left as it is"
        return 0
    fi

    choice="${SCOUT_CONFIG:-}"
    case "$choice" in
        ''|starter|full|none) ;;
        *) echo "SCOUT_CONFIG is '$choice', not starter, full or none; no config written" >&2; return 1 ;;
    esac
    # A release from before the starter set has only the whole file.
    has_starter=""
    if grep -q "^$starter_end" "$full"; then has_starter=yes; fi

    if [ -z "$choice" ] && [ -t 1 ] && (exec </dev/tty) 2>/dev/null; then
        echo
        echo "You have no scout config yet. Without one, Enter opens your editor, even on"
        echo "a folder. A ready-made one gives you these keys:"
        echo
        if [ -n "$has_starter" ]; then
            starter_of "$full" | list_actions
            echo
            echo "That is \"starter\". \"full\" adds search, more git, tests and builds for"
            echo "Rust, Node, Python, Go, make and just, and fixes for what recon finds."
            question="Use one? [y = starter, f = full, l = list full, N = not now] "
        else
            list_actions < "$full"
            question="Use it? [y/N] "
        fi
        echo
        while [ -z "$choice" ]; do
            printf '%s' "$question"
            answer=""
            read -r answer </dev/tty || { echo; answer=n; }
            case "$answer" in
                [yYsS]*) choice=starter ;;
                [fF]*) choice=full ;;
                [lL]*) echo; list_actions < "$full"; echo ;;
                ''|[nN]*) choice=none ;;
            esac
        done
    fi

    case "$choice" in
        starter|full) ;;
        *)
            echo "no config at $dest. To use the ready-made one later:"
            echo "  mkdir -p \"$confdir\" && cp \"$full\" \"$dest\""
            return 0 ;;
    esac
    if [ -z "$has_starter" ]; then choice=full; fi
    # noclobber: created here or not at all, never through a link.
    if ! (umask 077 && mkdir -p "$confdir" && set -C && : > "$dest") 2>/dev/null; then
        echo "could not create $dest; no config written" >&2
        return 1
    fi
    if [ "$choice" = starter ]; then starter_of "$full" > "$dest"; else cat "$full" > "$dest"; fi
    echo "config: wrote the $choice set to $dest"
    echo "  the first \`scout\` lists what it can run and asks you to approve it: answer y"
}

# put_ignore FILE: with no ignore file anywhere scout looks, put FILE there.
# It runs nothing and holds the rules scout uses anyway, so it is not a
# question; SCOUT_CONFIG=none still means nothing is written.
put_ignore() {
    confdir="${XDG_CONFIG_HOME:-$HOME/.config}/scout"
    ignore="$confdir/ignore"
    if [ "${SCOUT_CONFIG:-}" = none ]; then return 0; fi
    for f in "$ignore" "$HOME/.config/scout/ignore" /etc/scout/ignore; do
        if [ -e "$f" ] || [ -L "$f" ]; then
            echo "ignore file: yours at $f is left as it is"
            return 0
        fi
    done
    if ! (umask 077 && mkdir -p "$confdir" && set -C && cat "$1" > "$ignore") 2>/dev/null; then
        echo "could not create $ignore; scout uses the same rules without it" >&2
        return 0
    fi
    echo "ignore file: wrote $ignore (what the index leaves out: .git, caches, ...)"
}
# <<< config offer <<<

# Everything that acts is in here, called by the last line: a download cut
# short defines less than a whole function and so does nothing.
main() {
    for tool in curl tar; do
        command -v "$tool" >/dev/null 2>&1 || fail "$tool not found"
    done
    # A Mac may have a sha256sum of another lineage; its shasum is the known one.
    if [ "$(uname -s)" != "Darwin" ] && command -v sha256sum >/dev/null 2>&1; then
        checksum="sha256sum -c"
    elif command -v shasum >/dev/null 2>&1; then
        checksum="shasum -a 256 -c"
    else
        fail "neither sha256sum nor shasum found; refusing to install an unverified binary"
    fi

    machine="$(uname -s) $(uname -m)"
    # A terminal running under Rosetta reports an Intel Mac on Apple Silicon.
    if [ "$machine" = "Darwin x86_64" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = "1" ]; then
        machine="Darwin arm64"
    fi
    case "$machine" in
        "Linux x86_64") target=x86_64-unknown-linux-musl ;;
        "Linux aarch64"|"Linux arm64") target=aarch64-unknown-linux-musl ;;
        "Darwin x86_64") target=x86_64-apple-darwin ;;
        "Darwin arm64") target=aarch64-apple-darwin ;;
        *) fail "no release for this machine ($machine); use install.sh to build from source" ;;
    esac

    # Version: the argument, else the latest release tag.
    version="${1:-}"
    if [ -z "$version" ]; then
        version="$(fetch "https://api.github.com/repos/$repo/releases/latest" \
            | sed -n 's/.*"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1)"
        [ -n "$version" ] || fail "could not read the latest release tag from GitHub; pass a version"
    fi
    version="${version#v}"
    case "$version" in
        ''|*[!0-9A-Za-z._-]*) fail "version '$version' is not a release tag (digits, letters, dots, dashes)" ;;
    esac
    name="scout-$version-$target"

    previous=""
    if [ -x "$bindir/scout" ]; then
        previous="$("$bindir/scout" --version 2>/dev/null || true)"
    fi

    tmp="$(mktemp -d "${TMPDIR:-/tmp}/scout-install.XXXXXX")"
    trap 'rm -rf "$tmp"' EXIT
    # A signal must end the run, not only clean up after it.
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM

    echo "fetching $name..."
    fetch -o "$tmp/$name.tar.gz" "$base/v$version/$name.tar.gz" \
        || fail "download failed: $base/v$version/$name.tar.gz"
    fetch -o "$tmp/$name.tar.gz.sha256" "$base/v$version/$name.tar.gz.sha256" \
        || fail "checksum download failed: $base/v$version/$name.tar.gz.sha256"
    grep -q "$name.tar.gz" "$tmp/$name.tar.gz.sha256" \
        || fail "the checksum file does not name $name.tar.gz; nothing installed"
    (cd "$tmp" && $checksum "$name.tar.gz.sha256" >/dev/null 2>&1) \
        || fail "checksum mismatch for $name.tar.gz; nothing installed"
    tar xzf "$tmp/$name.tar.gz" -C "$tmp" || fail "could not extract $name.tar.gz; nothing installed"

    # Every member is checked before anything is installed, so a bad tarball
    # leaves the previous install whole.
    for member in scout scout.bash config.toml; do
        f="$tmp/$name/$member"
        if [ ! -f "$f" ] || [ -L "$f" ]; then
            fail "tarball has no regular file $member; nothing installed"
        fi
    done
    chmod 755 "$tmp/$name/scout"
    got="$("$tmp/$name/scout" --version 2>/dev/null)" \
        || fail "the downloaded binary does not run on this machine; nothing installed"
    [ "$got" = "scout $version" ] \
        || fail "the download reports '$got', not 'scout $version' (mis-tagged release or wrong mirror); nothing installed"

    mkdir -p "$bindir" "$sharedir" || fail "could not create $bindir or $sharedir"
    install -m755 "$tmp/$name/scout" "$bindir/scout"
    install -m644 "$tmp/$name/scout.bash" "$sharedir/scout.bash"
    install -m644 "$tmp/$name/config.toml" "$sharedir/config.toml"
    # A release from before the ignore file has none.
    has_ignore=""
    if [ -f "$tmp/$name/ignore" ] && [ ! -L "$tmp/$name/ignore" ]; then
        install -m644 "$tmp/$name/ignore" "$sharedir/ignore"
        has_ignore=yes
    fi
    if [ -n "$previous" ] && [ "$previous" != "$got" ]; then
        echo "updated: $previous -> $got ($bindir/scout)"
    else
        echo "installed: $got ($bindir/scout)"
    fi

    # Shell integration, once. The marker is what `scout recon` scans for; a
    # block that sources an older location is rewritten to this one.
    if [ -z "${SCOUT_NO_RC:-}" ]; then
        source_line="source \"$sharedir/scout.bash\""
        # No macOS shell has ~/.local/bin on its PATH, and the function in the
        # snippet needs to find the binary; most Linux distributions add it.
        path_line=""
        if [ "$(uname -s)" = "Darwin" ]; then
            path_line="case \":\$PATH:\" in *\":$bindir:\"*) ;; *) export PATH=\"$bindir:\$PATH\" ;; esac"
        fi
        rc_block() {
            printf '%s\n' "$marker"
            if [ -n "$path_line" ]; then printf '%s\n' "$path_line"; fi
            printf '%s\n%s\n' "$source_line" "$marker_end"
        }
        if [ -e "$rc" ] && [ ! -r "$rc" ]; then
            fail "$rc exists but is not readable; fix its mode or set SCOUT_RC"
        fi
        path_set=""
        if [ -f "$rc" ] && grep -Fxq "$marker" "$rc"; then
            # The block as it stands, or nothing unless it is exactly one start
            # line with one end line after it: without the end, a rewrite would
            # take the rest of the file for the block.
            rc_block > "$tmp/want"
            awk -v m="$marker" -v e="$marker_end" '
                $0 == m { starts++; inside = 1 }
                inside { block = block $0 "\n" }
                $0 == e { if (inside) ends++; else bad = 1; inside = 0 }
                END { if (starts == 1 && ends == 1 && !bad) printf "%s", block }' "$rc" > "$tmp/have"
            if [ ! -s "$tmp/have" ]; then
                fail "$got is installed, but $rc holds a damaged scout block and was left alone: remove its lines around '$marker' and run this again"
            elif cmp -s "$tmp/have" "$tmp/want"; then
                path_set="$path_line"
                echo "shell integration: already in $rc"
            elif grep -Fq "$sharedir/scout.bash" "$tmp/have"; then
                echo "shell integration: the scout block in $rc was edited by hand and is left as it is"
            else
                cp -p "$rc" "$rc.before-scout" || fail "could not back up $rc; it is unchanged"
                awk -v m="$marker" -v e="$marker_end" '$0 == m { skip = 1 } !skip { print } $0 == e { skip = 0 }' "$rc" > "$tmp/rc" \
                    || fail "could not rewrite $rc"
                rc_block >> "$tmp/rc"
                # Written in place, so a symlinked rc file stays one.
                cat "$tmp/rc" > "$rc" || fail "could not rewrite $rc; the original is $rc.before-scout"
                path_set="$path_line"
                echo "shell integration: updated in $rc (it sourced an older location; the old file is $rc.before-scout)"
            fi
        else
            { echo; rc_block; } >> "$rc"
            path_set="$path_line"
            echo "shell integration: added to $rc (open a new shell, or: source $rc)"
        fi
    fi

    case ":$PATH:" in
        *":$bindir:"*) ;;
        *) [ -n "${path_set:-}" ] || echo "note: $bindir is not on your PATH; add: export PATH=\"$bindir:\$PATH\"" ;;
    esac

    offer_config "$sharedir/config.toml"
    if [ -n "$has_ignore" ]; then put_ignore "$sharedir/ignore"; fi
    echo "next: scout index ~/projects (any folder you keep work in), then scout"
}

main "$@"
