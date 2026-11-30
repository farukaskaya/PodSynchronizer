#!/bin/sh
# Build podsync and install it into ~/.local/bin.
# No service, no background process: run it yourself in a terminal.
# Run from anywhere: ./deploy/install.sh
set -eu

cd "$(dirname "$0")/.."

BIN_DIR="${HOME}/.local/bin"

echo "Building..."
cargo build --release

echo "Installing to ${BIN_DIR}/podsync"
install -Dm755 target/release/podsync "${BIN_DIR}/podsync"

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) echo "warning: ${BIN_DIR} is not on your PATH" >&2 ;;
esac

cat <<EOF

Installed.

  Sync once      : podsync
  Watch terminal : podsync --watch     (Ctrl+C stops it)
  Preview        : podsync --dry-run

EOF
