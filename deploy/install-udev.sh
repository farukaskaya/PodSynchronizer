#!/bin/sh
# Install the udev rule that pops up the podsync panel when an iPod is plugged in.
#
# This is the only part that needs root, and it is a one-time step:
#     sudo ./deploy/install-udev.sh
#
# Nothing is added to autostart and no service stays running: udev invokes the
# helper at plug-in time only.
set -eu

cd "$(dirname "$0")/.."

LIBDIR="/usr/local/lib/podsync"
RULE="/etc/udev/rules.d/99-podsync.rules"

if [ "$(id -u)" -ne 0 ]; then
    echo "error: run this with sudo: sudo ./deploy/install-udev.sh" >&2
    exit 1
fi

target_user="${SUDO_USER:-}"
if [ -n "$target_user" ]; then
    target_home=$(getent passwd "$target_user" | cut -d: -f6)
    if [ ! -x "${target_home}/.local/bin/podsync" ]; then
        echo "warning: ${target_home}/.local/bin/podsync not found." >&2
        echo "         Run ./deploy/install.sh as ${target_user} first." >&2
    fi
fi

if ! command -v xterm >/dev/null 2>&1; then
    echo "warning: xterm is not installed; the panel cannot open." >&2
    echo "         Install it with: sudo pacman -S xterm" >&2
fi

echo "Installing helper scripts to ${LIBDIR}"
install -Dm755 deploy/udev/podsync-plug "${LIBDIR}/podsync-plug"
install -Dm755 deploy/udev/podsync-panel "${LIBDIR}/podsync-panel"

echo "Installing udev rule to ${RULE}"
install -Dm644 deploy/udev/99-podsync.rules "${RULE}"

echo "Reloading udev rules"
udevadm control --reload-rules
udevadm trigger --subsystem-match=block --action=add

cat <<EOF

Installed.

  Helper : ${LIBDIR}/podsync-plug
  Panel  : ${LIBDIR}/podsync-panel
  Rule   : ${RULE}

Plug in the iPod and a terminal panel appears, running podsync.
Nothing runs in the background between plug-ins.

Test without a reboot:
  sudo PODSYNC_PLUG_DRY_RUN=1 PODSYNC_PLUG_VERBOSE=1 ${LIBDIR}/podsync-plug

Remove it again:
  sudo rm ${RULE} ${LIBDIR}/podsync-plug ${LIBDIR}/podsync-panel
  sudo udevadm control --reload-rules
EOF
