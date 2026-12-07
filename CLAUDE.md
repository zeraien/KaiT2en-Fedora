# CLAUDE.md

Personal fork of [KaiT2en-Fedora](https://github.com/kaiT2en/KaiT2en-Fedora).
The fork's work is on the `touchbar` branch and concerns only the Touch Bar
daemon, `apps/t2-touchbar/` (`kait2en-touchbar`, Rust, GPL-3.0-or-later).
Hardware: MacBookPro16,1, panel 2170×60, KDE Plasma on Wayland (Hyprland is
also installed).

Fork goals: a tray layer (done) and system widgets (CPU, memory, temperature,
network graph, battery, clock, audio visualiser) modelled on the system bar of
[react-drm](https://github.com/dev-muhammad-adel/react-drm-for-touchbar)
(GPL-3.0-or-later; port logic with attribution, the code itself is
TypeScript).

## Branches and remotes

- `upstream` remote: kaiT2en/KaiT2en-Fedora. `main` tracks `upstream/main`
  and carries no fork commits.
- `origin` remote: the user's GitHub fork, zeraien/KaiT2en-Fedora (public).
- `touchbar`: upstream main plus the fork's work. Commits touching
  `apps/t2-touchbar/` use upstream's message style
  (`t2-touchbar: <summary>`) so they can go upstream as pull requests.
- Fork-only files (this file, `docs/superpowers/`) live in commits of their
  own, never mixed with `apps/` changes, so a pull-request branch can be cut
  without them.
- Upstream changes come in with `git fetch upstream` and
  `git merge upstream/main` into `touchbar`; no rebasing of published
  history.
- `/usr/local/src/KaiT2en-Fedora` is the system's install source, kept
  current by `kait2en-update`. Read it, never commit or branch there.
- The previous standalone repository (extracted history) is kept at
  `~/active-devel/widgets/touchbar-standalone`; it is superseded.

## Build and test

From `apps/t2-touchbar/`:

```sh
CARGO_HOME=~/.cache/kait2en/cargo-home cargo build --release --locked --offline
CARGO_HOME=~/.cache/kait2en/cargo-home cargo test --locked --offline
```

`--offline` works only with crates already in KaiT2en's cache. A new crate or
feature needs a normal online `cargo build` first. Keep `Cargo.lock`
committed; the Makefile builds with `--locked`.

The binary cannot be run from a shell: it needs the Touch Bar DRM device,
which belongs to the `kait2en-touchbar` group on `seat-touchbar`, and only the
user service may hold it. Arguments other than `--attach`, `--detach`,
`--status` and `--reset-learning` start the daemon. Even `--help` does.

## Deploying (never over /usr/local/bin)

`/usr/local/bin/kait2en-touchbar` belongs to KaiT2en; `kait2en-update`
reinstalls it when upstream changes `apps/t2-touchbar/`. The fork runs from
`~/.local/bin/kait2en-touchbar-fork` through a user-unit drop-in:

```sh
install -Dm755 apps/t2-touchbar/target/release/kait2en-touchbar ~/.local/bin/kait2en-touchbar-fork
systemctl --user restart kait2en-touchbar
```

The drop-in `~/.config/systemd/user/kait2en-touchbar.service.d/fork.conf`
(`ExecStart=%h/.local/bin/kait2en-touchbar-fork`) is in the `touchbar` GNU
Stow package of the dotfiles repo and must be stowed with
`stow --no-folding touchbar`: systemd ignores a `.service.d` directory that
is itself a symlink. Use the `dotfiles-stow` skill before touching it. Verify
with `systemctl --user show kait2en-touchbar -p DropInPaths -p NeedDaemonReload`
and `readlink /proc/$(systemctl --user show -p MainPID --value kait2en-touchbar)/exe`.

Restarting the service blanks the bar briefly; tell the user before doing
it. Logs: `journalctl --user -u kait2en-touchbar -f`. Removing the drop-in
and reloading returns to the upstream binary; a saved `mode = "tray"` then
makes it start from default state once.

## Architecture (apps/t2-touchbar)

- `main.rs`: `Runtime` state machine and the `poll()` loop. Each background
  source (Touch ID, keyboard backlight, levels, MPRIS, screensaver, tray) is
  a thread that sends on an `mpsc` channel and writes a byte to a
  `UnixStream` pair; the loop polls the read end. Follow this pattern for new
  sources; never block the loop on D-Bus or disk.
- `policy.rs`: `Mode` (the layers), the ring (`next`/`previous`, the tray
  only when `show_tray`), Fn hold toggling, persisted state with a learned
  timeout per mode.
- `renderer.rs`: `Layout` (buttons per mode, `Action`) and `Canvas`
  (tiny-skia drawing, key color dimmed by `set_level`).
- `tray.rs` / `icons.rs`: StatusNotifierHost thread and icon theme lookup.
- `keys.rs`: personal keys from `keys.toml`. `config.rs`: `touchbar.toml`
  with `deny_unknown_fields`, so new options must be added to `Config`.
- Layout and ring behaviour is covered by unit tests in `renderer.rs`,
  `policy.rs` and `main.rs`; extend them when adding a mode.

## Checking a layer without deploying

Ignored tests in `renderer.rs` render rows to PPM files.
`preview_tray` reads the live tray from the session bus:

```sh
KAIT2EN_TOUCHBAR_PREVIEW=/tmp/tb CARGO_HOME=~/.cache/kait2en/cargo-home \
  cargo test --offline preview_tray -- --ignored --nocapture
magick /tmp/tb/tray.ppm /tmp/tb/tray.png
```

## Conventions

- No backwards compatibility within the fork: nobody uses it yet. Rename and
  restructure freely; no aliases, migrations or code kept alive for earlier
  fork versions (user decision, 2026-12-07). Compatibility with *upstream*
  KaiT2en behaviour and files still matters for pull requests.

- Match the upstream style: SPDX header on new files, doc comments that say
  why, `anyhow` errors, `eprintln!("kait2en-touchbar: …")` for logs, a broken
  input is logged and skipped rather than taking the bar down.
- Lines stay within 100 columns (rustfmt defaults). `rustfmt` and `clippy`
  are not installed on this machine (`sudo dnf install rustfmt clippy`);
  until they are, format by hand.

## Open issues

1. **Fn hold does not switch layers.** keyd (`/etc/keyd/default.conf`,
   `[ids] *`, running since 2026-12-07; not in the previous boots) grabs the
   Apple internal keyboard (05ac:0340). Its virtual keyboard does not
   advertise `KEY_FN`, so the daemon never sees Fn. Affects the upstream
   binary equally (confirmed: stopping keyd restores the Fn hold). Decided
   fix, for later on its own branch: read Fn from the keyboard's raw HID
   reports (`/dev/hidraw*`, unaffected by keyd's grab) with a udev rule
   granting the `kait2en-touchbar` group access; offer upstream.
   keyd also grabs the daemon's own "T2 Touch Bar" virtual keyboard
   (1209:4b32), so keys sent from the bar pass through keyd's remaps.
2. **KeePassXC: tray tap does not restore a minimized window.** A click on
   its Plasma tray icon does; hiding via tray icon or bar tap and showing
   again works. Suspect Plasma's tray does more than `Activate(0, 0)` for
   minimized windows (e.g. passes coordinates, or KeePassXC toggles on
   window state). Not investigated yet.
3. **Tray order differs from the Plasma tray.** The bar uses the watcher's
   registration order. Plasma groups items by their `Category` property
   (ApplicationStatus, Communications, SystemServices, Hardware) and may
   apply its own sorting or user order from its applet config
   (`~/.config/plasma-org.kde.plasma.desktop-appletsrc`). Not investigated;
   likely fixable at least for the category grouping.
