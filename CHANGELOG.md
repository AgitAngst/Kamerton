# Changelog

All notable changes to Kamerton are documented here.
Versions before 1.5.0 are on the GitHub Releases page (release notes of each tag).

## 1.5.0 — 2026-12-21

The window was ported from egui (the `anvil-d3d` crate) to GPUI 0.3.0
(`anvil-gpui`, tag `gpui-kit-v0.2.0`). Behaviour, layout, settings format,
Russian/English texts and light/dark themes are unchanged; the tray, audio
core, hotkeys, profiles, rules, the Antresol pipe and CLI modes were kept as
they were. The toolchain is pinned to Rust 1.100.1 (`rust-toolchain.toml`),
the minimum GPUI 0.3.0 needs.

What changed under the hood:

- The flyout, the mixer window, the volume OSD and all pages (Settings,
  Hotkeys, Profiles, Rules) are now one GPUI view (`FlyoutView`) built from
  kit widgets (buttons, switches, sliders, tabs, menus, cards) plus Kamerton's
  own rows. The window is still pre-created hidden under the DWM cloak and
  opens in one step; tray/audio threads wake it through a gate (condvar +
  waker) instead of egui repaint requests.
- Media keys while recording a hotkey are captured with a low-level keyboard
  hook that is installed only for the duration of the capture (GPUI does not
  deliver media keys); the key itself is not swallowed, as before.
- Window snapshots for visual checks (`KAMERTON_SNAP`) come from `PrintWindow`
  instead of a captured egui frame; the environment switches are the same.
- The update checker no longer pulls the egui UI of `anvil-update`
  (`default-features = false`); the daily schedule lives in `update.rs`.

Known differences from 1.4.1: the "Tray icon" and "Icon colour" segmented
controls move their thumb instantly (no slide animation), kit text buttons
have no icons (menu items keep theirs), custom dropdown lists (profiles,
rules, night times) are mouse-driven, and the drag cursor does not switch to
"grabbing" mid-drag.

Both release builds were compared on the build PC with
`scripts/compare-gpui.py` (launch, warm tray open, idle/open CPU and RAM,
read-only functional checks; GPU counters had no per-process instances for
the hidden tray, so GPU usage is reported as not measured there); numbers
and limits are in `kamerton-scratch/reports/gpui.md`.
