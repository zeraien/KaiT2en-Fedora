# Touch Bar status row: widgets and tray, user-arranged

Date: 2026-12-07. Branch: `touchbar` of zeraien/KaiT2en-Fedora.
Code: `apps/t2-touchbar/` (`kait2en-touchbar`, Rust).

## Intent

The user wants the Touch Bar to show live system information next to the
tray icons, in the spirit of react-drm's "system bar" (photo the user shared;
react-drm: https://github.com/dev-muhammad-adel/react-drm-for-touchbar,
`linux-touchbar-control-center/app/systembar/page.tsx`, GPL-3.0-or-later):
CPU %, memory %, temperature, network throughput with a graph, battery,
clock, and optionally an audio visualiser. The KDE tray's own widgets cannot
be shown (they live inside plasmashell), so the daemon has to produce them.

Why this daemon and not react-drm: keeping the KaiT2en daemon's behaviour
(dark-first bar, learned timeouts, haptics, Touch ID prompt, swipe gestures)
and the tray layer built on this branch, without a Node.js runtime.

## Goals

- The fourth layer (today the "tray" layer) becomes the **status row**: one
  row holding widgets and the tray icons.
- The user decides which widgets appear, in which order, where the tray icons
  sit, and per-widget options, in a config file.
- Widget types: `clock`, `battery`, `cpu`, `memory`, `temperature`,
  `network`, `visualizer`, `tray`, `separator`, `spacer`.
- CPU and network can show a graph (sparkline of recent history).
- Values are coloured by level like react-drm (green / yellow / red), with an
  option for the monochrome key colour instead.
- A widget can start a command on tap (`run`, as personal keys do).

## Non-goals

- Burn-in avoidance and anything about showing widgets on the dark bar. The
  status row lights and times out like every other layer; the user will
  decide the burn-in approach later.
- Plasma applets (network manager UI, volume popup), weather, pomodoro,
  per-app panels, tray menus (dbusmenu).
- The Fn-key fix (keyd grabs the keyboard) and the KeePassXC tray issue:
  separate work.
- A GUI for arranging widgets.

## Anti-goals

- The bar must never stall on a slow read or a hung process: all sampling
  happens off the main loop.
- No change to the three existing layers' look or behaviour.
- No new runtime dependency for the default configuration. `cava` is needed
  only if the user adds a `visualizer`.
- No per-frame redraw loop while the bar is dark.

## Approaches considered

1. **Fixed status row**: hard-coded lineup, a few on/off switches in
   `touchbar.toml`. Least work; the user could not arrange anything.
2. **Widgets listed in a config file** (chosen): an ordered list in its own
   file, each entry with a type and options, the tray being one entry.
   Matches `keys.toml`, lets the user arrange widgets and tray freely, and
   the same list can later serve burn-in or dark-bar decisions.
3. **2 plus command widgets** (script output as a widget, like waybar custom
   modules): flexible, but a process per update and numbers parsed from
   text. Deferred; can be added as one more type later.

Also rejected: switching to react-drm (loses this daemon and the tray layer,
adds Node.js), and adding widgets to the tray row as a second fixed group
(no arrangement).

## What the user decided

- Everything lives on the fourth row; no fifth row.
- Arrangement of widgets and tray icons is up to the user via configuration.
- Approach 2.

## Design

### The layer

- `Mode::Tray` becomes `Mode::Status`, serialized as `"status"`.
- `show_tray` in `touchbar.toml` becomes `show_status`. Default `true`.
- No backwards compatibility with the tray build: nobody uses the fork yet,
  so old names, aliases and migrations are not kept (a state file saying
  `"tray"` simply falls back to defaults once). It leaves the layer out of the ring, and no
  sampler, tray host or visualizer runs when false.
- esc keeps its slot at the left, as on every layer. Swipes, Fn hold, the
  learned timeout and haptics work as on the other layers.

### Configuration file

`$XDG_CONFIG_HOME/kait2en-touchbar/status.toml` (falls back to
`~/.config/…`), next to `keys.toml`. Missing file: the daemon writes a
commented template **and** uses the built-in default list below. A broken
entry is logged and skipped; an unparsable file, or one without any
`[[item]]` (such as the untouched template), uses the default list. Restart
to apply, like `keys.toml`.

```toml
# Top-level options
interval_ms = 2000     # sampling period, 1000..10000
colors = true          # level colours; false draws everything in key_color

[[item]]
type = "cpu"
graph = true

[[item]]
type = "memory"

[[item]]
type = "temperature"

[[item]]
type = "network"
graph = true

[[item]]
type = "spacer"

[[item]]
type = "tray"

[[item]]
type = "battery"

[[item]]
type = "clock"
```

That list is the built-in default (react-drm order, tray before battery and
clock as in a desktop panel).

Common options for every item:

- `width`: width in pixels, overriding the type's default width.
- `run`: command started on tap through `systemd-run --user` (as
  `keys.toml`'s `run`). Without `run`, a tap on a widget only extends the lit
  period, like a touch on empty space of the other rows, whatever
  `activity_escape` says. `tray` ignores `run` (its icons are the buttons).

Per type:

| type | options | shows |
|---|---|---|
| `clock` | `format` (strftime, default `"%H:%M  %a %-d %b"`) | local time |
| `battery` | `show` = `"percent"` \| `"icon"` \| `"both"` (default `both`) | charge, charging state |
| `cpu` | `graph` (bool, default false) | total CPU % over the last interval |
| `memory` | none | used % (`MemTotal - MemAvailable`) |
| `temperature` | `sensor` (hwmon `name`, default `coretemp`), `label` (default first `Package` label, else `temp1`) | °C |
| `network` | `interface` (default automatic), `graph` (bool, default false) | ↓ and ↑ rates, graph of both |
| `visualizer` | `bars` (default 24), `framerate` (default 20) | audio spectrum via `cava` |
| `tray` | none | the tray icons, as the tray layer does today |
| `separator` | none | thin vertical line |
| `spacer` | none | empty, flexible space |

Only one `tray` and one `visualizer` item are allowed; further ones are
logged and skipped.

### Layout

- Items are placed left to right after esc, in file order.
- Every widget type has a default width chosen by the builder so that the
  default list fits a 2170 px panel with room for about five tray icons.
  `width` overrides it.
- `tray` is as wide as its icons, so it grows and shrinks with the tray. On
  the status row its icon cells are narrower than today's tray keys (which
  are media-key wide, about 173 px); the builder picks a cell width around
  2 to 2.5 times the icon size. `width` on `tray` is a maximum.
- **The tray gives way, never the widgets** (builder's call, approved with
  this document): the fixed items are laid out first; the tray then gets at
  most the space left (and at most its `width`), showing as many icons as
  fit, in tray order, the rest hidden. An app adding a tray icon can never
  push the clock or battery off the row. With no icons the tray collapses to
  nothing and its neighbours close up.
- Layout is recomputed whenever the tray changes; only the static overflow
  below depends on the configuration alone.
- `spacer` items share the space that is left equally. Without a spacer, the
  leftover space is at the right end.
- When the fixed items alone do not fit (the tray counted as empty), items
  are dropped from the end of the list until they do, and one line is logged
  when the configuration loads. Tray changes never log.
- Tray icons and widgets with `run` are drawn as keys (outline, pressed
  state). Other widgets are drawn flat (icon and value, no outline), so the
  row reads as a status strip rather than a row of buttons.

### Data

A sampler thread (new module) reads, every `interval_ms`:

- CPU: `/proc/stat` aggregate line, usage = 1 − Δidle / Δtotal
  (idle + iowait as idle).
- Memory: `/proc/meminfo`, used % = 1 − MemAvailable / MemTotal.
- Temperature: `/sys/class/hwmon/*/name` matching `sensor`, then the
  `temp*_input` whose `temp*_label` matches `label` (millidegrees). On this
  machine `coretemp` exists (T2 SMC sensors are also present as `t2smc`).
- Network: `/proc/net/dev` byte counters, rate = Δbytes / Δt. Automatic
  interface: the one with the default route in `/proc/net/route`; without a
  default route, the busiest interface that is not loopback and not the T2's
  internal USB link. The internal link is recognized by its sysfs device path
  passing through the T2 bridge (`apple_t2_bridge` / iBridge `05ac:8233`; on
  this machine it is `enp4s0f1u1`), not by name. Virtual interfaces
  (`docker*`, `veth*`, `br-*`, `virbr*`, `tun*` …) are skipped too.
- Battery: first `/sys/class/power_supply/*` with `type` = `Battery`.
  Percentage from `charge_now / charge_full` when both exist (tiny-dfr does
  this on T2 Macs; `capacity` lags), else `energy_now / energy_full`, else
  `capacity`. `status`: Charging, Full, Discharging.
- Clock: no sampling; formatted at draw time with `strftime` via `libc`
  (no new crate). The row redraws at minute boundaries (or seconds, if the
  format contains seconds) while visible.

The sampler keeps a history per graphed value, long enough for the widest
graph. It samples continuously, including while the bar is dark, so a graph
is full when the row lights; it is a thread that sleeps between samples and
does not wake the main loop while the status row is not shown. It only runs
when the status layer is enabled and the list contains a sampled widget.

Snapshots go to the main loop the same way MPRIS and tray updates do
(mpsc channel plus wake socket), and only redraw when the status row is
visible.

### Visualizer

- Runs `cava` with a generated config (raw output, binary 8-bit, mono,
  `bars`, `framerate`), as react-drm does, reading frames from its stdout on
  a thread.
- `cava` runs only while the status row is visible and the list has a
  `visualizer`; it is stopped when the bar goes dark or the layer changes.
- Not installed: the item shows nothing and one line is logged.
- Bars are coloured from warm (bass) to cool (treble) when `colors = true`.

### Colours and look

- Level colours as in react-drm: CPU, memory green below 50 %, yellow below
  80 %, red above; temperature green below 65 °C, yellow below 82 °C, red
  above; battery green while charging, red at or below 10 %, yellow at or
  below 25 %, else key colour.
- `colors = false`: everything in `key_color`.
- All colours dim with the key level, like the tray's colour icons.
- Small icons per widget (CPU, memory, thermometer, arrows, battery) in the
  bar's own drawing style. Any borrowed artwork must be license-compatible
  (react-drm uses Material Design icons, Apache-2.0) and credited in
  `THIRD-PARTY-NOTICES.md`.

### Code structure

New modules keep the change separate from upstream code for easy merges and
a possible upstream pull request: status-row configuration and layout,
sampler, visualizer, widget drawing. `main.rs`, `renderer.rs`, `policy.rs`
and `config.rs` change only where the layer, poll sources and drawing hook
in. The existing `tray.rs` / `icons.rs` stay; the tray becomes one item of
the status row.

### Testing

- Unit tests: config parsing (defaults, unknown type skipped, duplicate tray
  skipped, template without items gives the default list), layout (order,
  spacer distribution, static overflow dropping, tray limited to the space
  left and to `width`, empty tray collapsing), parsers fed with fixture text (`/proc/stat`, `/proc/meminfo`,
  `/proc/net/dev`, `/proc/net/route`, power supply), rate and percentage
  arithmetic, level colour thresholds.
- An ignored preview test renders the status row from live data to a PPM,
  like `preview_tray`, for visual checks without deploying.
- Deploying follows the fork's `CLAUDE.md`.

### Documentation

- `apps/t2-touchbar/README.md`: the status row, `status.toml` format and
  types (upstream-style, so it can go into a pull request).
- `config/touchbar.toml`: `show_status`.

## Left to the builder

- Default widths per type, icon artwork, fonts sizes, separator spacing,
  graph styling (line vs. filled, scaling), number formatting (B/K/M rates).
- Exact module names and how drawing code is split.
- Template wording for the generated `status.toml`.
