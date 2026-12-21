# Changelog

All notable changes to Kamerton are documented here.
Versions before 1.5.0 are on the GitHub Releases page (release notes of each tag).

## Unreleased

- Tray memory: the GPUI window is now created lazily, on the first request
  (tray click, IPC show, volume OSD), instead of being pre-created hidden at
  startup. Until then there is no window, no window surface, no first frame
  (glyphs/textures) and no window threads — the GPUI application init itself
  still loads the d3d11/dwrite modules (76 modules before the first open vs
  84 after). Measured private bytes in the tray before the first open dropped
  from 36.9–57.3 MB (512fdf5, same-period pairs) to 15.5 MB, below the
  egui 1.4.1 figure of 27.8 MB. After the first open the resident set matches
  the baseline within same-period pairs (environment drift is ±20 MB, so
  small differences are not significant); the first open pays window creation
  once (0.09–0.27 s across measurements vs 0.03–0.08 s), warm opens are
  unchanged (~13 ms), and no growth was measured over repeated open/hide
  cycles. A stuck OPENING state (frame never scheduled) now recovers on the
  next tray click instead of ignoring clicks forever.
  Numbers and method: `kamerton-scratch/reports/gpui-memory.md`,
  `scripts/profile-gpui-memory.py`.
- Window corners (owner, 2026-12-21): the flyout and the mixer window got
  decorative light-metal corner plates along the rounded-corner arc in all
  four corners — a highlight along the middle of the band and a shaded inner
  edge, inside the window outline and clear of the content. Window
  backgrounds are transparent now, so outside the arc the desktop shows
  through instead of the white D3D `Opaque` corners. No plates on the volume
  OSD or in high-contrast mode. Verified on real windows over a solid
  backing in both themes (`kamerton-scratch/gpui/profile/corners6/`).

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
