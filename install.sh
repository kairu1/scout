#!/usr/bin/env sh
# scout installer: build from source, install to ~/.local/bin, point at
# the shell snippet. Deliberately NEVER writes a config into the
# discovery chain: a shipped config would pre-trust itself, and the trust
# prompt must see your first config.
#
#   ./install.sh                 # install to ~/.local/bin
#   PREFIX=/opt/tools ./install.sh   # install to $PREFIX/bin
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
prefix="${PREFIX:-$HOME/.local}"
bindir="$prefix/bin"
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

command -v cargo >/dev/null 2>&1 || {
    echo "install.sh: cargo not found — install Rust via https://rustup.rs first" >&2
    exit 1
}

echo "building scout (release)..."
(cd "$here" && cargo build --locked --release --target-dir "$here/target")

mkdir -p "$bindir"
install -m755 "$here/target/release/scout" "$bindir/scout"
echo "installed: $bindir/scout ($("$bindir/scout" --version))"

case ":$PATH:" in
    *":$bindir:"*) ;;
    *) echo "note: $bindir is not on your PATH; add to $default_rc: export PATH=\"$bindir:\$PATH\"" ;;
esac

cat <<MSG

next steps:
  1. shell integration (makes Enter cd your shell); the marker lines let
     \`scout recon\` report which rc file sources it:
       printf '\\n# >>> scout shell integration >>>\\nsource "%s"\\n# <<< scout shell integration <<<\\n' '$here/shell/scout.bash' >> '$default_rc'
  2. config (optional; built-in defaults work without one):
       mkdir -p ~/.config/scout
       cp $here/examples/config.toml ~/.config/scout/config.toml
     first launch will show a trust prompt for these actions; answer y.
  3. index something, then look at it:
       scout index ~/projects
       scout recon
MSG
