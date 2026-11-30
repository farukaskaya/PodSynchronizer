# IPodSynchronizer

One-way, incremental music sync from a local folder to a **Rockbox** iPod.
Linux only.

- Copies new and changed files, skips everything already there.
- Preserves subfolders (`Chills/`, `Metal/`, …).
- Never deletes anything: files that exist only on the iPod are listed at the end.
- Verifies every copy by byte size.
- **A terminal panel pops up when you plug the iPod in**, shows the sync, and
  waits for Enter before closing.
- **Nothing runs in the background.** No daemon, no service, no cron, no timer.
  Between plug-ins there is no podsync process at all.
- No external crates, no config file — just one binary plus a one-time udev rule.

## Install

Two steps, both one-time.

**1. The binary** (as your normal user):

```sh
./deploy/install.sh
```

Builds and installs `~/.local/bin/podsync`.

**2. The plug-in trigger** (needs root, once):

```sh
sudo ./deploy/install-udev.sh
```

Installs `/usr/local/lib/podsync/podsync-plug`, `podsync-panel` and the udev rule
`/etc/udev/rules.d/99-podsync.rules`, then reloads udev.

That is the whole install. Nothing is registered to autostart.

## Using it

Plug the iPod in. A terminal window appears:

```
[2026-11-29 22:48:17Z] ...
Source:      /home/you/Documents/Music
Destination: /run/media/you/VICTIMSCREA/Music  (auto-detected)
Source files: 266 (5.1 GiB)
On iPod:      260 (5.0 GiB)

To copy: 6 new, 0 updated (120.4 MiB)

[1/6] add    VIN - Granule/02 - Fever Dream.flac (18.2 MiB) ... ok
...
Done: copied 6 of 6 file(s) (120.4 MiB), 260 already up to date, in 3.1s.
```

The window stays open so you can read the summary; press Enter to close it.

You can also run it by hand any time:

```sh
podsync                  # sync once and print a report
podsync --dry-run        # show what would be copied, change nothing
podsync -q               # only print files that were copied
podsync -s ~/Music/New   # use a different source folder
podsync -d /run/media/$USER/IPOD   # point at the iPod root or its Music folder
podsync --watch          # optional: stay in a terminal and sync on plug-in
```

| Option | Meaning |
| --- | --- |
| `-s`, `--source <DIR>` | Source folder. Default: `~/Documents/Music` |
| `-d`, `--dest <DIR>` | iPod `Music` folder, or the iPod root (`Music/` is appended automatically). Default: auto-detect |
| `-n`, `--dry-run` | Preview only |
| `-q`, `--quiet` | Only print files that are copied, plus warnings and errors |
| `--if-mounted` | Exit successfully and silently when no iPod is attached |
| `-w`, `--watch` | Foreground listener: waits for events, syncs on plug-in. Ctrl+C stops it |
| `-h`, `--help` | Show help |
| `-V`, `--version` | Show version |

Auto-detection looks under `/run/media/<user>`, `/media/<user>`, `/media`,
`/Volumes` and `/mnt` for a mounted volume containing a `.rockbox` folder.
If more than one is connected, the tool stops and asks you to choose with `--dest`.

## How the plug-in panel works

```
kernel uevent (USB storage added)
   └─ udev rule 99-podsync.rules
        └─ /usr/local/lib/podsync/podsync-plug   (short-lived, exits in seconds)
             ├─ skips non-USB devices immediately
             ├─ finds the user with an active X11/Wayland session
             ├─ waits up to 15 s for a mounted volume containing .rockbox
             ├─ not a Rockbox iPod? exits silently, no window
             └─ otherwise: systemd-run --user --machine=<user>@.host
                  └─ xterm → podsync-panel → podsync
```

Why this shape:

- **udev** is the only thing that sees a plug-in without a resident process.
  It runs the helper at that moment and nothing in between.
- The helper needs **no polling daemon**: it lives for a few seconds per plug-in.
- `systemd-run --user --machine=<user>@.host` puts the window in *your* graphical
  session with *your* permissions, even though udev started the helper as root.
- The fixed transient unit name (`podsync-popup`) means several events from one
  plug-in can't open several windows.

Test the helper without unplugging anything:

```sh
sudo PODSYNC_PLUG_DRY_RUN=1 PODSYNC_PLUG_VERBOSE=1 /usr/local/lib/podsync/podsync-plug
```

Remove the plug-in trigger:

```sh
sudo rm /etc/udev/rules.d/99-podsync.rules \
        /usr/local/lib/podsync/podsync-plug \
        /usr/local/lib/podsync/podsync-panel
sudo udevadm control --reload-rules
```

Requires `xterm` (`sudo pacman -S xterm`) and a running graphical session.

## How files are matched

A source file is considered **already synced** when the iPod has a file with:

1. the same relative path, compared **case-insensitively** (the iPod uses FAT32), and
2. the same **byte size**.

Everything else is copied:

- missing on the iPod → **add**
- present but a different size → **update** (overwritten in place)

Timestamps and audio tags are not compared. If you re-encode a file so its size stays identical,
delete the old copy; size-based matching cannot see that difference. Content hashing was
deliberately left out to keep repeated syncs fast (~0.2 s for 260 files).

## What is ignored

- Symlinks (skipped and counted, so a link loop can't hang the scan).
- OS metadata: `.DS_Store`, `Thumbs.db`, `desktop.ini`, and AppleDouble `._*` files.
- Files larger than 4 GiB are reported as errors instead of being copied (FAT32 limit).

## Safety

- Source folder and destination must be different, and the destination may not live inside the source.
- The destination must sit on an actual **mounted volume** (checked via `/proc/self/mountinfo`).
  An unplugged iPod leaves its mountpoint folder behind; that folder is refused, so copies can
  never silently land on your root filesystem.
- A copy is only counted as successful if the destination size matches the source size.
- Existing iPod-only files are never touched. To see them, run the sync; they are listed.
- Two syncs can never run at once: a lock in `$XDG_RUNTIME_DIR` serialises them, and a stale lock
  from a crashed run is detected and cleaned up.
- Use `--dry-run` first if you want to see the plan.

## After syncing

If you browse by database on the iPod, rebuild it in Rockbox: **Database → Update Now**.
If you browse by files/folders, no action is needed.

## Exit status

| Code | Meaning |
| --- | --- |
| `0` | Everything synced (or nothing to do) |
| `1` | Some files failed to copy |
| `2` | Bad arguments, missing source/destination, or ambiguous iPod |

## Layout

```
src/main.rs                 entry point and module list
src/cli.rs                  argument parsing and the help text
src/scan.rs                 folder walking, copy with a size check
src/plan.rs                 deciding what to add, update or skip
src/device.rs               finding and validating the iPod's mount
src/lock.rs                 single-instance lock
src/report.rs               everything printed to the terminal
src/sync.rs                 one-run orchestration
src/watch.rs                foreground plug-in listener
src/util.rs                 timestamps and human-readable sizes
deploy/install.sh           build + install the binary to ~/.local/bin
deploy/install-udev.sh      install the udev rule and helper (root)
deploy/udev/99-podsync.rules  what the kernel runs on plug-in
deploy/udev/podsync-plug    short-lived helper: wait for mount, open panel
deploy/udev/podsync-panel   what runs inside the popped-up terminal
Cargo.toml                  package + binary name
```
