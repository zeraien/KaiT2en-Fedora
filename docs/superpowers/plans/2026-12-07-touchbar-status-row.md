# Touch Bar Status Row Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the fourth Touch Bar layer into a user-arranged status row of system widgets (clock, battery, CPU, memory, temperature, network, audio visualiser) and the tray icons.

**Architecture:** An ordered item list from `status.toml` drives a pure layout function. A sampler thread reads `/proc` and `/sys` and sends per-item readings over the existing channel-plus-wake-socket pattern. A `cava` child process feeds the visualiser only while the row is visible. Widgets are drawn by a child module of the renderer, so they can use `Canvas` internals.

**Tech Stack:** Rust 2024, tiny-skia, resvg, ab_glyph, zbus, toml, serde, libc. No new crates.

**Spec:** `docs/superpowers/specs/2026-12-07-touchbar-status-row-design.md`

All paths below are relative to `apps/t2-touchbar/`. Commands run from there with
`export CARGO_HOME=~/.cache/kait2en/cargo-home` set.

## Global Constraints

- No new crates; `cargo build --release --locked --offline` and `cargo test --locked --offline` must pass after every task.
- New files start with `// SPDX-License-Identifier: GPL-3.0-or-later`. Lines ≤ 100 columns (no rustfmt on this machine).
- Logs: `eprintln!("kait2en-touchbar: …")`. A bad input is logged and skipped; nothing panics on user files or `/proc`/`/sys` content.
- No backwards compatibility with the tray build: no aliases, no migrations.
- The main loop never blocks on disk, D-Bus or child processes; sampling and `cava` run on threads.
- The media, F-key and special rows look and behave exactly as before.
- `interval_ms` default 2000, accepted 1000..=10000 (out of range: clamp and log). `colors` default true.
- Defaults: clock `format = "%H:%M  %a %-d %b"`; battery `show = "both"`; cpu/network `graph = false` unless set; temperature `sensor = "coretemp"`, label = first `temp*_label` starting with `Package`, else `temp1`; visualizer `bars = 24` (4..=64), `framerate = 20` (5..=60).
- At most one `tray` and one `visualizer` item; later ones are logged and skipped.
- Built-in default list (also used for a file with no `[[item]]`): cpu (graph), memory, temperature, network (graph), spacer, tray, battery, clock.
- Level colours: CPU and memory Good < 50 %, Warn < 80 %, else Bad; temperature Good < 65 °C, Warn < 82 °C, else Bad; battery Good while Charging or Full, Bad ≤ 10 %, Warn ≤ 25 %, else Neutral. Good `#4ade80`, Warn `#fde047`, Bad `#f87171`, Neutral = key colour. `colors = false`: everything key colour. All dim with the key level.
- Logic ported from react-drm (thresholds, rate formatting, cava setup) is credited in `THIRD-PARTY-NOTICES.md`.

## Review Focus

- A `status.toml` with broken TOML, an unknown `type`, a wrong option type or an out-of-range number: the daemon starts, logs, and shows the default list or skips the item (Task 2 tests).
- No battery, no `coretemp`, or a vanished network interface: the widget shows `–` and nothing panics (Task 4 tests with a fixture root lacking those files).
- Network counters going backwards (interface reset, Wi-Fi reconnect): the rate is 0, never a huge or negative number (Task 3 test).
- A clock format that `strftime` cannot fill (empty result, longer than the buffer): falls back to `%H:%M` (Task 5 test).
- Many tray icons (20) on a narrow span: the tray shows what fits and every widget keeps its place (Task 6 test).

---

### Task 1: Rename the tray layer to the status layer

**Files:**
- Modify: `src/policy.rs`, `src/config.rs`, `src/main.rs`, `src/renderer.rs`, `config/touchbar.toml`

**Interfaces:**
- Produces: `Mode::Status` (serde `"status"`), `PersistentState.status: LearnedTimeout`, `Config.show_status: bool`, `Mode::next(self, status: bool)`, `Mode::previous(self, status: bool)`.

- [ ] **Step 1: Rename in tests first.** In `policy.rs` tests rename `tray_joins_the_ring_only_when_enabled` to `status_joins_the_ring_only_when_enabled` and `disabled_tray_is_not_restored` to `disabled_status_is_not_restored`, using `Mode::Status` and `cfg.show_status`. Add to the latter: a state file containing `mode = "tray"` loads as `PersistentState::default()` mode (`Mode::Media`).
- [ ] **Step 2: Run `cargo test --locked --offline policy`.** Expected: compile errors (`Mode::Status`, `show_status` undefined).
- [ ] **Step 3: Rename everywhere.** `Mode::Tray` → `Mode::Status`, field `tray` → `status`, `show_tray` → `show_status` (no serde alias), doc comments say "status row". `config/touchbar.toml`: replace the `show_tray` block with `show_status = true` and a comment: "A fourth row with system widgets and the apps' tray icons, arranged in status.toml."
- [ ] **Step 4: Run `cargo test --locked --offline`.** Expected: all pass.
- [ ] **Step 5: Commit** `t2-touchbar: rename the tray layer to the status layer`.

### Task 2: status.toml configuration

**Files:**
- Create: `src/status_config.rs`
- Modify: `src/main.rs` (add `mod status_config;` only)

**Interfaces:**
- Produces:
  ```rust
  pub enum BatteryShow { Percent, Icon, Both }
  pub enum Kind {
      Clock { format: String }, Battery { show: BatteryShow }, Cpu { graph: bool }, Memory,
      Temperature { sensor: String, label: Option<String> },
      Network { interface: Option<String>, graph: bool },
      Visualizer { bars: u16, framerate: u16 }, Tray, Separator, Spacer,
  }
  pub struct Item { pub kind: Kind, pub width: Option<u16>, pub run: Option<String> }
  pub struct StatusConfig { pub interval_ms: u64, pub colors: bool, pub items: Vec<Item> }
  pub fn parse(body: &str) -> StatusConfig      // never fails; logs and falls back
  pub fn default_items() -> Vec<Item>
  pub fn path() -> PathBuf                      // $XDG_CONFIG_HOME/kait2en-touchbar/status.toml
  pub fn load() -> StatusConfig                 // missing file: write template, use defaults
  ```
  All types derive `Clone, Debug, PartialEq`.

- [ ] **Step 1: Write failing tests** in `status_config.rs`:
  - `empty_file_gives_default_list`: `parse("")` and `parse("# only comments\n")` → `items == default_items()`, `interval_ms == 2000`, `colors == true`.
  - `items_keep_file_order_and_options`: body with `cpu` (`graph = true`, `width = 300`), `clock` (`format = "%H:%M"`, `run = "kclock"`), `tray` → three items in that order with those values; clock `width == None`.
  - `bad_items_are_skipped`: `type = "weather"`, `type = "cpu"` with `graph = "yes"`, `type = "memory"` with `colour = 1` (unknown key) are skipped; a valid `memory` after them remains.
  - `second_tray_and_visualizer_are_skipped`: two `tray`, two `visualizer` → one of each, the first.
  - `numbers_are_clamped`: `interval_ms = 50` → 1000; `interval_ms = 60000` → 10000; visualizer `bars = 2` → 4, `framerate = 500` → 60.
  - `broken_toml_gives_default_list`: `parse("[[item]\n")` → default list.
  - `defaults_fill_type_options`: `type = "temperature"` → `sensor == "coretemp"`, `label == None`; `type = "battery"` → `show == Both`; `type = "clock"` → format `"%H:%M  %a %-d %b"`.
- [ ] **Step 2: Run `cargo test --locked --offline status_config`.** Expected: fail to compile.
- [ ] **Step 3: Implement.** Parse the file into `toml::Table`; read `interval_ms`/`colors`; take `item` as an array and convert each element on its own (a typed `#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]` enum per element, `width`/`run` included in every variant or read before conversion), so one bad element is logged with its index and skipped. `load()` creates the template like `keys::create_template` (never overwrites); the template documents every type and option from the spec table, all commented out.
- [ ] **Step 4: Run `cargo test --locked --offline status_config`.** Expected: PASS.
- [ ] **Step 5: Commit** `t2-touchbar: status.toml for the status row`.

### Task 3: System readers (pure parsers)

**Files:**
- Create: `src/sampler.rs` (parsers section)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq)] pub struct CpuTimes { pub total: u64, pub idle: u64 }
  pub fn parse_cpu(stat: &str) -> Option<CpuTimes>          // aggregate "cpu " line, idle = idle + iowait
  pub fn cpu_percent(previous: CpuTimes, now: CpuTimes) -> f32   // 0..=100, 0 when no time passed
  pub fn parse_memory_percent(meminfo: &str) -> Option<f32> // (1 - MemAvailable/MemTotal) * 100
  pub fn parse_net_dev(text: &str) -> Vec<(String, u64, u64)>   // (name, rx bytes, tx bytes)
  pub fn default_route(route: &str) -> Option<String>       // /proc/net/route, Destination 00000000, RTF_UP
  pub fn rate(previous: u64, now: u64, seconds: f64) -> f64 // bytes/s; 0 when now < previous or seconds <= 0
  pub fn is_virtual(name: &str) -> bool                     // lo, docker*, veth*, br-*, virbr*, tun*, tap*, wg*
  pub fn is_t2_internal(device_path: &Path) -> bool         // canonical path contains "apple_t2_bridge" or "apple-bce"
  #[derive(Clone, Copy, Debug, PartialEq)] pub enum BatteryState { Charging, Full, Discharging, Unknown }
  pub fn parse_battery_state(status: &str) -> BatteryState
  pub fn battery_percent(dir: &Path) -> Option<f32>         // charge_now/charge_full, else energy_*, else capacity
  pub fn find_temperature(hwmon: &Path, sensor: &str, label: Option<&str>) -> Option<PathBuf>
  ```

- [ ] **Step 1: Write failing tests** with literal fixture text (copy real lines from this machine's `/proc` files):
  - `cpu_usage_from_two_samples`: two `/proc/stat` bodies whose aggregate lines differ by total 1000 and idle 750 → `cpu_percent == 25.0`; identical samples → 0.
  - `memory_used_percent`: `MemTotal: 1000 kB`, `MemAvailable: 250 kB` → 75.0; missing `MemAvailable` → `None`.
  - `net_dev_counters`: two-header-line body with `wlp5s0` and `lo` → both with the right rx/tx columns (rx = field 1, tx = field 9).
  - `counter_reset_gives_zero_rate`: `rate(5000, 100, 2.0) == 0.0`; `rate(1000, 3000, 2.0) == 1000.0`; `rate(0, 10, 0.0) == 0.0`.
  - `default_route_interface`: route body with a `00000000` line for `wlp5s0` (flags `0003`) and a subnet line for `enp4s0f1u1` → `Some("wlp5s0")`; without a default line → `None`.
  - `virtual_interfaces`: `lo`, `docker0`, `veth12`, `br-x`, `virbr0`, `tun0` true; `wlp5s0`, `enp4s0f1u1` false.
  - `t2_link_detected_by_device_path`: temp dir with a symlink chain whose target path contains `apple_t2_bridge.vhci.0/usb7` → true; a plain PCI path → false.
  - `battery_prefers_charge_ratio`: temp dir with `charge_now = 7301000`, `charge_full = 7390000`, `capacity = 99` → ≈ 98.8; only `capacity = 42` → 42.0; empty dir → `None`. `parse_battery_state`: "Charging", "Full", "Discharging", "Not charging" → Unknown.
  - `temperature_sensor_lookup`: temp hwmon tree with `hwmon1/name = t2smc` and `hwmon6/name = coretemp`, `temp1_label = Package id 0` → path of `hwmon6/temp1_input`; label `Some("Core 0")` with `temp2_label = Core 0` → `temp2_input`; sensor `k10temp` → `None`.
- [ ] **Step 2: Run `cargo test --locked --offline sampler`.** Expected: fail to compile.
- [ ] **Step 3: Implement the parsers** (`mod sampler;` in `main.rs`). Tolerate extra spaces and missing fields by returning `None`.
- [ ] **Step 4: Run `cargo test --locked --offline sampler`.** Expected: PASS.
- [ ] **Step 5: Commit** `t2-touchbar: readers for CPU, memory, network, battery and temperature`.

### Task 4: Sampler thread and readings

**Files:**
- Modify: `src/sampler.rs`

**Interfaces:**
- Consumes: Task 2 `Item`, `Kind`; Task 3 parsers.
- Produces:
  ```rust
  pub const HISTORY_LEN: usize = 120;
  #[derive(Clone, Debug, PartialEq)]
  pub enum Reading {
      Cpu { percent: f32, history: Vec<f32> },
      Memory { percent: f32 },
      Temperature { celsius: f32 },
      Network { interface: String, rx: f64, tx: f64, history: Vec<(f64, f64)> },
      Battery { percent: f32, state: BatteryState },
  }
  pub struct Sampler { /* root: PathBuf, per-item state */ }
  impl Sampler {
      pub fn new(root: PathBuf, items: &[Item]) -> Self;
      pub fn sample(&mut self, seconds: f64) -> Vec<Option<Reading>>; // one entry per item, index-aligned
  }
  pub fn watch(items: &[Item], interval_ms: u64)
      -> Result<Option<(Receiver<Vec<Option<Reading>>>, UnixStream)>>; // None: no sampled item
  ```
  Items that are not sampled (clock, tray, visualizer, separator, spacer) get `None`.

- [ ] **Step 1: Write failing tests** using a temp fixture root (`proc/stat`, `proc/meminfo`, `proc/net/dev`, `proc/net/route`, `sys/class/power_supply/BAT0/*`, `sys/class/hwmon/hwmonN/*`, `sys/class/net/<if>/device` symlink):
  - `readings_follow_item_order`: items `[clock, memory, cpu]` → `[None, Some(Memory{..}), Some(Cpu{..})]`.
  - `cpu_history_grows_and_caps`: 130 samples with changing stat → `history.len() == HISTORY_LEN`, last value equals `percent`.
  - `network_auto_uses_default_route`, `network_auto_skips_t2_link`: no default route, the T2-linked interface busiest → the other interface chosen.
  - `missing_sources_give_none`: empty fixture root → every sampled item `None`, no panic.
  - `named_interface_that_disappears`: `interface = "wlp5s0"` absent from `net/dev` → `None`.
- [ ] **Step 2: Run `cargo test --locked --offline sampler`.** Expected: fail.
- [ ] **Step 3: Implement** `Sampler` (first CPU/network sample yields 0 % / 0 B/s; temperature path resolved once and re-resolved when a read fails) and `watch` (thread named `status-sampler`, `root = "/"`, sleeps `interval_ms`, sends every sample, writes one byte to the wake socket, ends when the receiver is gone).
- [ ] **Step 4: Run `cargo test --locked --offline sampler`.** Expected: PASS.
- [ ] **Step 5: Commit** `t2-touchbar: status sampler thread`.

### Task 5: Formatting and level colours

**Files:**
- Create: `src/status_format.rs`

**Interfaces:**
- Consumes: Task 3 `BatteryState`.
- Produces:
  ```rust
  pub fn format_rate(bytes_per_second: f64) -> String     // "999B", "12K", "1.5M", "2.3G"
  #[derive(Clone, Copy, Debug, PartialEq)] pub enum Level { Good, Warn, Bad, Neutral }
  pub fn percent_level(percent: f32) -> Level
  pub fn temperature_level(celsius: f32) -> Level
  pub fn battery_level(percent: f32, state: BatteryState) -> Level
  pub fn strftime_tm(format: &str, tm: &libc::tm) -> Option<String>  // None: empty or too long (128 B buffer)
  pub fn clock_text(format: &str, epoch_seconds: i64) -> String       // localtime_r; fallback "%H:%M"
  pub fn clock_has_seconds(format: &str) -> bool                      // %S %T %s %r %X %c
  pub fn ms_to_next_tick(epoch_ms: i64, seconds: bool) -> u64         // to the next second or minute
  ```

- [ ] **Step 1: Write failing tests:** `rates_are_compact` (0 → "0B", 999 → "999B", 12_345 → "12K", 1_500_000 → "1.5M", 2_300_000_000 → "2.3G"); `levels_match_thresholds` (49.9 Good, 50 Warn, 79.9 Warn, 80 Bad; 64.9 °C Good, 65 Warn, 82 Bad; battery 50 Discharging Neutral, 25 Warn, 10 Bad, 5 Charging Good, 100 Full Good); `strftime_formats_a_fixed_time` (a `libc::tm` for 2026-12-07 14:05:09 with `"%H:%M"` → "14:05", `"%Y"` → "2026", `""` → `None`, a 200-char literal format → `None`); `clock_falls_back_on_bad_format` (`clock_text("", 0)` has 5 chars and a `:`); `seconds_detection`; `next_tick` (`ms_to_next_tick(61_500, false) == 58_500`, `(61_500, true) == 500`).
- [ ] **Step 2: Run `cargo test --locked --offline status_format`.** Expected: fail.
- [ ] **Step 3: Implement** with `libc::localtime_r` and `libc::strftime` (CString format, 128-byte buffer).
- [ ] **Step 4: Run `cargo test --locked --offline status_format`.** Expected: PASS.
- [ ] **Step 5: Commit** `t2-touchbar: formatting and level colours for status widgets`.

### Task 6: Status row layout

**Files:**
- Create: `src/status_layout.rs`

**Interfaces:**
- Consumes: Task 2 `Item`, `Kind`.
- Produces:
  ```rust
  pub const ITEM_GAP: u16 = 16;
  pub const TRAY_CELL: u16 = 88;   // tray icon key width on the status row
  pub const TRAY_GAP: u16 = 10;    // between tray icons
  pub fn default_width(kind: &Kind) -> u16;
  #[derive(Clone, Copy, Debug, PartialEq)] pub struct Slot { pub item: usize, pub left: u16, pub right: u16 }
  #[derive(Clone, Debug, PartialEq)] pub struct StatusLayout {
      pub slots: Vec<Slot>,             // widgets, separators (not spacers, not tray)
      pub tray: Vec<(u16, u16)>,        // one span per shown tray icon, in tray order
      pub dropped: Vec<usize>,          // items removed by static overflow
  }
  pub fn layout(items: &[Item], start: u16, end: u16, tray_icons: usize) -> StatusLayout;
  ```
  Default widths: clock 290; battery 160; cpu 140, with graph 300; memory 140; temperature 140; network 230, with graph 380; visualizer 240; separator 2; spacer 0 (flexible); tray `n × TRAY_CELL + (n − 1) × TRAY_GAP`. `width` overrides; on `tray` it is the maximum.

- [ ] **Step 1: Write failing tests:**
  - `items_follow_file_order`: default list, `start = 10`, `end = 2160`, 3 tray icons → slot items in order cpu, memory, temperature, network, battery, clock; tray spans lie between network and battery; spans never overlap; every gap ≥ `ITEM_GAP`.
  - `spacers_share_leftover`: two spacers → the free space splits equally (±1 px); no spacer → free space at the right end.
  - `tray_gives_way`: 20 tray icons → every widget still placed with its default width; `1 <= tray.len() < 20`, and the last tray span ends at least `ITEM_GAP` before battery's slot.
  - `tray_width_is_a_maximum`: tray `width = 200` with 5 icons → 2 icons.
  - `empty_tray_collapses`: 0 icons → `tray` empty and no double gap between its neighbours.
  - `static_overflow_drops_from_the_end`: items summing to 3000 px on a 2150 px span → trailing items in `dropped`, the rest placed.
- [ ] **Step 2: Run `cargo test --locked --offline status_layout`.** Expected: fail.
- [ ] **Step 3: Implement.** Order: drop from the end until fixed widths + gaps fit (tray counted empty); give the tray `min(icons, maximum, leftover)` cells; split the rest across spacers; place left to right.
- [ ] **Step 4: Run `cargo test --locked --offline status_layout`.** Expected: PASS.
- [ ] **Step 5: Commit** `t2-touchbar: layout for the status row`.

### Task 7: Drawing the status row

**Files:**
- Create: `src/renderer/widgets.rs` (child module: `mod widgets;` in `renderer.rs`, so it can use private `Canvas` fields)
- Modify: `src/renderer.rs`

**Interfaces:**
- Consumes: Tasks 2, 4, 5, 6.
- Produces:
  - `Action::Run(usize)` (item index), `Glyph::Widget(usize)`.
  - `Layout.slots: Vec<Slot>` (flat widgets); `Layout::status(width: u16, physical_escape: bool, items: &[Item], tray_icons: usize) -> Layout`: esc as on every row, tray spans as `Action::Tray(i)` buttons, items with `run` as buttons with `Glyph::Widget(item)` and `Action::Run(item)`, other slots in `layout.slots`. `Layout::tray` and its "no tray icons" notice are removed.
  - `Canvas::set_status(&mut self, items: Vec<Item>, colors: bool)`, `Canvas::set_readings(&mut self, readings: Vec<Option<Reading>>)`, `Canvas::set_spectrum(&mut self, bars: Vec<u8>)`.
  - `Canvas::keys` draws `layout.slots` flat, then buttons; `Glyph::Widget` draws the widget inside the key outline.

- [ ] **Step 1: Write failing tests** in `renderer.rs`: `status_layout_has_tray_buttons_and_run_keys` (items `[cpu, tray, clock{run}]`, 2 icons → buttons `Tray(0)`, `Tray(1)`, `Run(2)`; cpu in `slots`); `status_row_draws_values` (a canvas with readings `Memory{percent: 42.0}` → some pixels in the slot's span differ from black; a `None` reading still draws `–`); replace the old tray tests with status equivalents. Extend the ignored preview: `preview_status` renders the default list with live `Sampler::new("/".into(), ..).sample(2.0)` (two samples 1 s apart) and live tray items to `status.ppm`.
- [ ] **Step 2: Run `cargo test --locked --offline renderer`.** Expected: fail.
- [ ] **Step 3: Implement drawing.** Each widget: small icon (drawn with tiny-skia in the style of the existing `Icon` shapes), value text in `KEY_FONT_SIZE`, level colour per Task 5 (`colors = false` → key colour), everything scaled by the key level. Graphs: CPU one line, network rx and tx lines, auto-scaled to the visible history maximum, in the right part of the slot. Battery: icon outline filled to the percentage, bolt while charging, per `show`. Separator: 1.5 px line at 30 % key colour. Visualizer: `bars` vertical bars, height ∝ value, warm-to-cool when `colors`.
- [ ] **Step 4: Run `cargo test --locked --offline`** and the preview: `KAIT2EN_TOUCHBAR_PREVIEW=/tmp/tb cargo test --offline preview_status -- --ignored`, convert with `magick /tmp/tb/status.ppm /tmp/tb/status.png`, look at it. Expected: tests pass; widgets legible, nothing overlapping.
- [ ] **Step 5: Commit** `t2-touchbar: draw status widgets`.

### Task 8: Wire the status row into the daemon

**Files:**
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: Tasks 1–7.
- Produces: `Runtime.status: StatusConfig`; `fn status_shown(&self) -> bool` (`visible && mode == Status && touch_id == Idle`); `fn readings_changed(&mut self, readings: Vec<Option<Reading>>) -> Result<()>`.

- [ ] **Step 1: Write failing tests** in `main.rs` for any pure helper you introduce, at least `row_layout_status_uses_items` (`row_layout(Mode::Status, …, items, 2)` returns the same buttons as `Layout::status`).
- [ ] **Step 2: Run `cargo test --locked --offline`.** Expected: fail.
- [ ] **Step 3: Implement.**
  - `Runtime::new`: `status_config::load()` when `show_status`, `canvas.set_status(..)`; log the items in `layout(items, start, end, 0).dropped` once.
  - `row_layout(mode, width, physical_escape, custom, items, tray_icons)`: `Mode::Status` → `Layout::status`.
  - Poll: sampler wake fd (from `sampler::watch`) at the next free index; drain to the latest reading, `canvas.set_readings`, redraw only if `status_shown()`.
  - Tray changes recompute the layout (already via `present_keys`).
  - `press_button`: `Action::Run(item)` → `CustomKey::run(command)`.
  - `resolve_pending` `None` branch: when lit and `mode == Status`, extend `deadline_ms` by the learned timeout.
  - Clock: `clock_next_ms: Option<u64>` set from `ms_to_next_tick` while `status_shown()` and the list has a clock; included in `next_timeout`; `tick` redraws when due and re-arms.
- [ ] **Step 4: Run `cargo test --locked --offline` and `cargo build --release --locked --offline`.** Expected: pass, no warnings.
- [ ] **Step 5: Deploy and check on the bar** (fork `CLAUDE.md`: install to `~/.local/bin/kait2en-touchbar-fork`, tell the user, restart). Expected: swipe to the fourth row shows the default list with live values; tray taps still activate; the clock turns over on the minute; `journalctl --user -u kait2en-touchbar` has no errors.
- [ ] **Step 6: Commit** `t2-touchbar: status row with live widgets`.

### Task 9: Audio visualiser

**Files:**
- Create: `src/visualizer.rs`
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: Task 2 `Kind::Visualizer`; Task 7 `Canvas::set_spectrum`.
- Produces:
  ```rust
  pub fn cava_config(bars: u16, framerate: u16) -> String
  pub fn read_frames(reader: impl Read, bars: usize, on_frame: impl FnMut(Vec<u8>) -> bool)
  pub struct Visualizer { /* bars, framerate, child */ }
  impl Visualizer {
      pub fn new(bars: u16, framerate: u16) -> Result<(Self, Receiver<Vec<u8>>, UnixStream)>;
      pub fn set_running(&mut self, running: bool);   // spawn or kill+wait cava
  }
  ```

- [ ] **Step 1: Write failing tests:** `config_requests_raw_8bit_mono` (output contains `bars = 24`, `framerate = 20`, `method = raw`, `data_format = binary`, `bit_format = 8bit`, `channels = mono`, `raw_target = /dev/stdout`); `frames_are_split_by_bar_count` (`read_frames` over a 10-byte cursor with `bars = 4` yields 2 frames, the partial tail ignored; returning false from `on_frame` stops reading).
- [ ] **Step 2: Run `cargo test --locked --offline visualizer`.** Expected: fail.
- [ ] **Step 3: Implement.** Config written to `std::env::temp_dir()` (the unit has `PrivateTmp=true`); `cava -p <file>` with stdout piped, a reader thread per process sends frames and writes the wake byte; a spawn error is logged once and `set_running(true)` does nothing afterwards. In `main.rs`: create the `Visualizer` only when the list has one; `fn sync_visualizer(&mut self)` calls `set_running(self.status_shown())`, invoked after `wake`, `go_dark_inner`, `switch_mode` and `touch_id_changed`; frames → `canvas.set_spectrum` and redraw when shown; kill on exit.
- [ ] **Step 4: Run `cargo test --locked --offline`.** Expected: PASS. With `cava` installed (`sudo dnf install cava`, ask the user) and a `visualizer` item, deploy and check bars move with audio and `pgrep cava` is empty while the bar is dark.
- [ ] **Step 5: Commit** `t2-touchbar: audio visualiser on the status row`.

### Task 10: Documentation

**Files:**
- Modify: `README.md`, `THIRD-PARTY-NOTICES.md`, `/CLAUDE.md` (repo root, fork-only commit)

- [ ] **Step 1: README.** Replace the tray-layer paragraph with a status-row section in upstream style: what it shows, `status.toml` location, top-level options, every type with its options (the spec table), layout rules (order, spacers, tray gives way), `run`, the `cava` requirement, `show_status`.
- [ ] **Step 2: THIRD-PARTY-NOTICES.md.** Credit react-drm (Muhammad Adel, GPL-3.0-or-later, https://github.com/dev-muhammad-adel/react-drm-for-touchbar) for the system bar's thresholds, rate format and cava setup; credit any borrowed icon artwork with its license.
- [ ] **Step 3: Verify** `cargo test --locked --offline` passes (no code change expected).
- [ ] **Step 4: Commit** `t2-touchbar: document the status row`. Then, separately, update the fork `CLAUDE.md` architecture list (`status_config.rs`, `status_layout.rs`, `sampler.rs`, `status_format.rs`, `visualizer.rs`, `renderer/widgets.rs`) and the preview command, commit `fork: CLAUDE.md for the status row`, push.
