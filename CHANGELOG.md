# Changelog

All notable changes to Kamerton are documented here.
Versions before 1.5.0 are on the GitHub Releases page (release notes of each tag).

## 1.8.0 — 2026-12-22

- Reassign a shortcut from a disconnected device, another device, an application or a global action directly in Hotkeys.
- Review the current action, destination and any shortcut being replaced before confirming. Cancel with Escape or by switching tabs.
- Keep both bindings intact if Windows rejects registration or either assignment changes before confirmation. Other shortcuts on the original device are preserved.

## 1.7.5 — 2026-12-22

- Outline the entire app row on hover in the tray and standalone mixers, including
  the volume slider and mute button, without shifting controls or changing their hit areas.
- Show the outline only when Windows routing is available and another visible device
  of the same direction exists. Exclude system sounds and hide the outline during a drag.

## 1.7.4 — 2026-12-22

- Show a translucent copy of the application's icon under the pointer in both mixers.
  Keep the name beside it and move the label to the left near the right edge.
- Give the icon and the full name and route line separate drag handles clear of the
  volume slider. A click without dragging still opens route details.
- Consume pointer movement, scrolling and button release during a drag, including
  after Escape. Protect volume, balance and mute controls beneath the pointer.
- Pause tray and outside-window volume scrolling while the primary mouse button is down.
- Isolate demo slider and mute interactions from Windows audio during gesture checks.

## 1.7.3 — 2026-12-22

- Click an app name, icon or route label to inspect the full current session and Windows
  assignment. Show the assigned device even when playback is still using the previous one.
- Track drag motion and release across the window. Exclude volume sliders, clip targets
  to the visible list and distinguish a click from a drag. Demo drops now move the app.
- Apply routing to distinct process IDs across devices of the same flow. Verify console
  and multimedia assignments and refresh the route cache even after partial failure.
- Remember microphone assignments separately from playback devices. Preserve mixer
  changes during unrelated settings saves and refresh routes when switching windows.
- Avoid reapplying startup rules when a session moves. Respect manual volume changes
  during ducking and resume normal ducking on the next call.
- Keep the standalone mixer within the work area, skip saving screenshot positions,
  and offer app hotkey editing only in the tray window. Capture Alt+media shortcuts.

## 1.7.2 — 2026-12-22

- Keep the flyout stationary when hovering over a route label. Show the full device name
  in a tooltip and retain expanded details for keyboard navigation.
- Handle drops before the controls inside the target device and keep dragging while the
  left mouse button is held. Explain when no other compatible device is visible.
- Check the assigned endpoint with Windows before saving the route. Report the result
  in both mixer windows. Keep input and output session assignments separate.

## 1.7.1 — 2026-12-22

- Restore drag-and-drop feedback in the tray flyout and standalone mixer. Drag an app
  by its name or icon to highlight compatible devices and outline the current drop target.
- Keep the app label inside the window near the pointer and truncate long names.
- In demo mode, report the drop target when tracing is enabled and skip Windows routing.

## 1.7.0 — 2026-12-22

- Manage playback devices, microphones and apps directly in Settings → Hidden. Hide or
  restore a source without changing Windows volume, routing or default devices.
- List each app once across audio sessions. Keep hidden apps and disconnected devices
  available for restoration after a restart.
- Omit hidden devices from routing choices and the tray menu. Show where to restore sources
  when all devices are hidden.
- Refresh the standalone mixer when it regains focus. Preserve visibility changes made
  from the tray when saving the mixer window position.

## 1.6.2 — 2026-12-22

- Choose an app before creating a Per app rule. The picker lists active playback sessions
  and apps remembered by Kamerton. Canceling the picker leaves the rules unchanged.
- Add apps directly from Hotkeys → Apps. Explicitly added cards survive a restart even
  without a shortcut. Remove a card and its shortcuts together without deleting its rules.
- Keep delete confirmations inside the card. Press Escape or click the close button to cancel.
- Limit the flyout to the monitor's work area and scroll to newly added cards in long lists.
- Reserve space for the clear button, show the full shortcut on hover and hide the tooltip
  and clear button while recording a replacement.

## 1.6.1 — 2026-12-22

- Optimize release builds for size by default, including local packages and GitHub releases.
  With full LTO, one code generation unit and stripped symbols, the new profile reduced
  the local Windows x64 executable from 20,047,872 to 9,073,152 bytes on the same source.
- Abort the process on a Rust panic after the panic hook runs, including on background
  threads. Release builds skip stack unwinding. Debug builds keep their previous behavior.

## 1.6.0 — 2026-12-22

- Show compact device names beside routed apps. Similar headphone models remain distinguishable
  before hovering. Tab to the app slider to reveal the longer name.
- Open an app's context menu with Shift+F10 on its slider. Escape now follows the Back button
  through settings pages and closes the flyout from the main view.
- Navigate dropdowns with Up and Down, commit with Enter or Space, and cancel with Escape.
  Position each list at its own field and restore focus when the list closes.
- Add inline help for app routing, the logarithmic volume scale and ducking in Russian and English.
- Align appearance controls and shorten the icon color label. Increase contrast for update details,
  portable mode and hotkey instructions. Separate empty-state text from profile and rule actions.
- Use the recording-specific empty state for microphones in the standalone mixer.

## 1.5.1 — 2026-12-21

- Removed: the decorative corner glints on the flyout and mixer windows.
  The windows keep their normal rounded
  corners; window backgrounds stay transparent, so outside the arc the
  desktop shows through instead of the white D3D `Opaque` corners.
- Fixed: a white square patch outside the bottom rounded corners of the
  flyout (devices + apps page). The footer strip's background was painted
  square and GPUI's `overflow_hidden` clip is rectangular, so the strip
  leaked past the root's rounded corners on both bottom sides. The footer
  background is now painted by a canvas along a path with bottom corner
  radii (window radius minus the root border), so the strip itself follows
  the arc. Verified on real tray and standalone windows over a solid
  backing in both themes, cropped strictly to the client area: pixels
  outside all four arcs match the backing, inside pixels follow the footer
  and card colours.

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
  own rows. The tray window is created lazily on the first request (tray
  click, IPC show, volume OSD) instead of being pre-created hidden at
  startup, and opens in one step; tray/audio threads wake it through a gate
  (condvar + waker) instead of egui repaint requests. Measured private bytes
  in the tray before the first open dropped from 36.9–57.3 MB (same-period
  pairs against the pre-created window) to 15.5 MB, below the egui 1.4.1
  figure of 27.8 MB; until then there is no window, surface, first frame or
  window threads (the GPUI application init itself still loads the
  d3d11/dwrite modules: 76 before the first open vs 84 after). The first open
  pays window creation once (0.09–0.27 s vs 0.03–0.08 s), warm opens are
  unchanged (~13 ms), no growth over repeated open/hide cycles, and a stuck
  OPENING state now recovers on the next tray click. Measured with
  `scripts/profile-gpui-memory.py` (private bytes, working set and allocation
  breakdown over the tray lifecycle: before opening, open, hidden, repeated
  cycles).
- Media keys while recording a hotkey are captured with a low-level keyboard
  hook that is installed only for the duration of the capture (GPUI does not
  deliver media keys); the key itself is not swallowed, as before.
- Window snapshots for visual checks (`KAMERTON_SNAP`) come from `PrintWindow`
  instead of a captured egui frame; the environment switches are the same.
- The update checker no longer pulls the egui UI of `anvil-update`
  (`default-features = false`); the daily schedule lives in `update.rs`.
- Window corners (owner, 2026-12-21): a short silver-white hairline glint
  (1 logical px thick, 15 px along the arc) at each rounded corner of the
  flyout and the mixer window, right inside the corner edge. Window
  backgrounds are transparent now, so outside the arc the desktop shows
  through instead of the white D3D `Opaque` corners. No glint on the volume
  OSD or in high-contrast mode. Verified on real windows over a solid
  backing in both themes, cropped strictly to the client area.

Known differences from 1.4.1: the "Tray icon" and "Icon colour" segmented
controls move their thumb instantly (no slide animation), kit text buttons
have no icons (menu items keep theirs), custom dropdown lists (profiles,
rules, night times) are mouse-driven, and the drag cursor does not switch to
"grabbing" mid-drag.

Both release builds were compared on the build PC with
`scripts/compare-gpui.py` (launch, warm tray open, idle/open CPU and RAM,
read-only functional checks; GPU counters had no per-process instances for
the hidden tray, so GPU usage is reported as not measured there).
