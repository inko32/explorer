# Ribbon, menu, and popup TODO

## Constraints

- Explorer and `iced-ribbon` use one iced source, revision, feature set, and patched overlay. Each crate declares its dependency, but Cargo resolves one package instance; do not vendor another iced copy.
- Explorer retains its state, YAML configuration, command IDs, filesystem operations, icon-pack policy, and message dispatch. The library owns reusable UI and geometry.
- There is one shared menu scene/renderer. Ribbon and Explorer can own separate open-menu state without duplicating the renderer.
- Do not create a generic `iced-popup` crate before a stable non-ribbon hosting API justifies it.

## 1. Extract `iced-ribbon` — completed

- [x] Added `iced-ribbon/` as a workspace member and local path dependency, with reusable framework, specification, image, theme, scene, widget, and popup modules.
- [x] Kept Explorer command dispatch in `src/model/ribbon.rs` and the application commanding adapter in `src/ribbon/mod.rs`.
- [x] Added explicit font, timing, theme, and named-image integration inputs instead of application dependencies in the library.
- [x] Moved all three self-drawn window styles into `iced-ribbon/src/window.rs`: Win8, Win8.1, and Win10 frames, title bars, caption buttons, contextual blocks, and resize handling.
- [x] Kept `assets/ribbon.yaml`, `assets/win81theme.yaml`, user overrides, and Explorer message mapping in application adapters (`src/ribbon/mod.rs` and `src/border.rs`).
- [x] Centralized iced in `[workspace.dependencies]`; Unix alone adds the `wayland` feature.
- [x] Kept `[patch."https://github.com/iced-rs/iced"]` at `target/iced-overlay` for both crates.
- [x] Updated Makefile check/test/clippy targets to cover the workspace.
- [x] Verified `make tree ARGS='-i iced'`: one `iced v0.15.0-dev` at `target/iced-overlay`, used by both Explorer and `iced-ribbon`.

## 2. Consolidate menus — completed

`iced-ribbon/src/menu.rs` now owns the data-driven item model, scene construction, drawing, hit testing, submenu geometry, standalone overlay/layer hosts, and bounds-aware placement.

All previous `src/menu.rs` consumers use it:

- [x] File selection, folder background, and archive menus.
- [x] Navigation-pane menus.
- [x] Details column settings and filter menus.
- [x] Scrollbar menus.
- [x] Drag-and-drop choice menus.
- [x] Address-bar history, selector, and subdirectory dropdowns.
- [x] Ribbon dropdown/context menus and the application menu's command column.

The shared item API supports labels, icons, shortcuts, standalone and attached separators, enabled/disabled state, bold rows, check marks, nested items, tooltips, and activation events. Explorer's `menu.yaml` validation, menu construction, open handlers, and dispatch remain in `src/menu.rs` and `src/model/`.

The Wayland `xdg_popup` path now paints the same shared scene instead of maintaining separate menu geometry and drawing logic.

## 3. Window/screen borders — shared placement completed

- [x] Added shared flip/clamp placement on both axes, including oversized menus and nested submenu scenes.
- [x] Added unit coverage for edge flipping, oversized-menu clamping, separators, and row hit testing.
- [x] Reused the placement helper in ribbon overlays and both Explorer in-window hosts.
- [x] Preserved the existing Wayland compositor constraint adjustment (`FlipX | FlipY | SlideX | SlideY`).
- [ ] Manually exercise all four window corners, very small windows, long menus, nested submenus, DPI changes, and fractional scaling.
- [ ] Optional future work: if ribbon popups must also escape the native window, introduce one popup-host interface with an in-window fallback and adapt the existing Wayland host. This requires native lifecycle, grabs, focus/dismissal, keyboard routing, submenu ownership, scale conversion, and platform fallbacks; do not patch iced merely to bypass clipping.

## 4. Popup crate decision — completed

- [x] Kept ribbon popup hosting in `iced-ribbon/src/widget/popup.rs`.
- [x] Extracted the reusable menu without forcing galleries, color/font pickers, overflow panels, and minimized tabs into a generic abstraction.
- [x] Did not create `iced-popup/`; reconsider only for proven generic overlay/native-host mechanics shared by non-ribbon consumers.

## Validation performed

- [x] `make check` — passed for the workspace.
- [x] `make test` — 89 Explorer tests and 17 `iced-ribbon` tests passed.
- [x] `make clippy` — no `iced-ribbon` warnings; three unrelated pre-existing Explorer warnings remain in `src/file_ops_ui/mod.rs` and `src/icon_pngs.rs`.
- [x] `make build` — release build passed.
- [x] `timeout 12s make run` — application launched and stayed running until the intentional timeout.
- [x] `git diff --check` — passed.
- [ ] Manually exercise tabs, dropdowns, galleries, application menu, QAT, overflow, minimized popups, keyboard input, all three window frames, and each context-menu location.

## Patched iced location

- Patch file: `deps/iced-raw-handle.patch`.
- Pinned revision: `ICED_REV` in `Makefile` (`2603a80a0cf376d22d1475fb9da548607d0580ac`).
- Generated source: `target/iced-overlay`.
- Default real tmpfs path: `/tmp/zramfs_inkodaily/explorer-rs-build/target/iced-overlay`.
- Generation: `make setup-iced`.

The overlay is generated and gitignored, not a separately maintained fork.
