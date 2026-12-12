# ADR 0003 — Linux support

Date: 2026-12-12

## Context

RustLabs is built on libobs 32.1.0 and talks to it through `libobs-wrapper` and
`libobs-simple`. The first release was Windows-only. The Linux port has to keep the same
engine version, ship a preview, and build installable packages in CI without maintaining a
second OBS build.

## Decision

### Runtime

Use the official **OBS Studio 32.1.0 Ubuntu 24.04 x86_64 `.deb`** as the Linux runtime
distribution. `scripts/fetch-obs.sh --linux` downloads it, verifies the pinned SHA-256, and
extracts `usr/local` into `obs-dist/32.1.0`. That tree contains `libobs.so.0`, the plugins,
`obs-browser` with CEF, data files, helpers, and headers. It has the same ABI as the
`obs-build-32.1.0` runtime used on Windows, so the crates stay pinned to 32.1.0.

Builds set `LIBOBS_PATH=$PWD/obs-dist/32.1.0/lib/x86_64-linux-gnu`. The `libobs` crate then
skips pkg-config, uses its pre-generated Linux bindings, and links against the fetched
library. For development, `crates/obs-runtime/build.rs` symlinks the runtime next to the
Cargo profile, stages `libobs.so*`, and adds an `$ORIGIN` rpath so Cargo binaries and tests
start without `LD_LIBRARY_PATH`.

Packages install the runtime under `/usr/lib/rustlabs-obs` and the executable carries
`$ORIGIN/../lib/rustlabs-obs` in its runpath. `RUSTLABS_OBS_ROOT` is set at startup from
`/usr/lib/rustlabs-obs` (or `$APPDIR/usr/lib/rustlabs-obs`). The OBS helpers are added to
`PATH`, and bundled helper files are made executable on first start.

### Capture

- Display: the `linux_general_screen_capture` source (X11 XSHM/XComposite or PipeWire).
- Window: `linux_general_window_capture` (XComposite or PipeWire portal).
- Game: mapped to window capture. Linux has no equivalent of the Windows hook.
- Webcam: `v4l2_input`.
- Audio: `pulse_output_capture` / `pulse_input_capture` (PipeWire's Pulse compatibility).
- Text: `text_ft2_source` with the `Sans` font.
- Window listing: `_NET_CLIENT_LIST` over X11. On a Wayland session the picker offers one
  entry and OBS opens the desktop portal.

### Preview

The preview is a native X11 override-redirect window positioned over the Angular
placeholder. OBS renders into it with `ObsWindowHandle::new_from_x11`. The selection border
and handles are child windows because OBS repaints the parent every frame.

Wayland cannot position a native popup without a compositor-specific protocol, so the
desktop defaults to `GDK_BACKEND=x11` (XWayland) when `DISPLAY` is set. Setting
`RUSTLABS_LINUX_BACKEND=wayland` keeps native Wayland capture but disables the preview.

## Consequences

- Positive: one engine version and one source of truth for plugins on both platforms.
- Positive: browser sources and alert boxes work out of the box on Linux.
- Positive: the `.deb` and AppImage are produced by the same Tauri build as Windows.
- Negative: the Linux runtime is pinned to the Ubuntu 24.04 build. Older distributions need
  newer system libraries, and the `.deb` declares the package names from 24.04.
- Negative: the AppImage still relies on the OBS runtime's system libraries; it is not a
  fully self-contained bundle.
- Negative: native Wayland preview is not implemented. XWayland is the supported preview
  path for now.
