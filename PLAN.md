# PLAN.md — RustLabs

> A lightweight, open-source streaming studio built in Rust on top of libobs. It's a replacement for Streamlabs Desktop without the Electron overhead.

**How to use this plan (for AI agents):** Work top to bottom. Each phase has checkboxes plus an **Exit criteria** block. Don't start a phase until the previous phase's exit criteria pass. Tick boxes (`- [x]`) as you finish them and commit after each one. If a task turns out wrong or impossible, don't silently skip it. Add a note under **Decision log** at the bottom and move on.

---

## 1. Why this exists

Streamlabs Desktop is a GPL-3.0 app built on **Electron + OBS**. Its UI is several Electron windows talking over IPC, and it reaches OBS through `obs-studio-node`, a Node wrapper around libobs. The OBS core is fast. The overhead comes from the Electron/Node layers around it, and streamers pay for that overhead on the same machine they're gaming on.

**Pitch:** the Streamlabs experience (themes, alerts, widgets, multistream, chat dock), on the same OBS engine, with a native Rust core and a small Tauri UI. It should start fast and stay out of the way of your game.

**Positioning vs. alternatives**
- **vs. OBS Studio:** friendlier, creator-focused UX (alerts, widgets, chat, one-click go-live). OBS is powerful but setup-heavy.
- **vs. Streamlabs Desktop:** lighter, fully open, and free multistream with no paywall (Streamlabs gates it behind Ultra).
- **Built-in hooks for future modules:** voice-command polls ("Jim") and an AI censor that holds the output on a short delay. Both are much easier when you own the output pipeline (see Phase 7).

## 2. Goals / non-goals

**Goals (v1.0)**
- Scenes, sources, audio mixer, preview, studio mode
- Go live to Twitch, YouTube, Kick, or any custom RTMP/SRT target
- Multistream to several targets at once
- Local recording and a replay buffer
- Browser sources, so existing Streamlabs/StreamElements alert and widget URLs just work
- Import OBS scene collections (and Streamlabs scene collections where feasible)
- Windows first, then Linux (X11/XWayland), then macOS. Linux uses the same OBS runtime and a native X11 preview.

**Non-goals (v1.0)**
- Writing our own video compositor or encoders (libobs does this)
- A hosted alert/widget service (use existing providers' URLs)
- Video editing, clipping, or cloud features
- Mobile apps

**Performance targets.** Measure a Streamlabs baseline on the same machine in Phase 0, then hit:
- Idle RAM (app open, 1 scene, previewing): **≤ 40% of Streamlabs**
- CPU overhead while streaming 1080p60 (NVENC), excluding the encoder itself: **≤ 50% of Streamlabs**
- Cold start to usable preview: **< 2 s**
- Installer: **< 150 MB** including the OBS runtime (Streamlabs is ~500 MB)

## 3. Licensing (decide now, not later)

- libobs is **GPL-2.0-or-later**, so this app **must be GPL**. Use **GPL-3.0-or-later**.
- Never copy Streamlabs Desktop source into this repo without keeping GPL-3.0 notices. Prefer clean implementation. Its UX is a reference, not code to paste.
- Don't use "Streamlabs" or "OBS" in the product name or logo. "Compatible with OBS scene collections" in the copy is fine.

## 4. Stack

| Layer | Choice | Notes |
|---|---|---|
| Core engine | **libobs** (OBS 32.x) via `libobs` + `libobs-wrapper` crates | Prebuilt headless OBS binaries from the `libobs-rs/libobs-builds` releases |
| App shell | **Tauri v2** | Rust backend, system webview frontend |
| UI | **Angular** (standalone components, signals) + Tailwind | Matches existing projects |
| State/IPC | Tauri commands + events, typed with `tauri-specta` | One source of truth for TS types |
| Secrets | `keyring` crate (Windows Credential Manager / macOS Keychain) | Stream keys and OAuth tokens never go in plain JSON |
| Config | JSON in the app data dir, versioned with migrations | Scene collections, settings |
| Logging | `tracing` + rolling file appender | Plus an in-app log viewer |
| Packaging | Tauri bundler (MSI/NSIS, DMG) + auto-updater | Signed builds |

## 5. Architecture

```
┌──────────────────────────── Tauri app ────────────────────────────┐
│  Angular UI (webview)                                              │
│   scenes · sources · mixer · docks · settings · go-live            │
│        │  invoke(cmd) / listen(event)       ▲                      │
│        ▼                                    │                      │
│  Rust backend                                                      │
│   ├─ obs_runtime  ── owns the libobs thread, all OBS calls go here │
│   ├─ scenes       ── scene/source/filter/transition CRUD           │
│   ├─ audio        ── volmeter callbacks → throttled UI events      │
│   ├─ outputs      ── stream targets, recording, replay buffer      │
│   ├─ platforms    ── Twitch / YouTube / Kick OAuth + metadata      │
│   ├─ collections  ── save/load/import (OBS, Streamlabs JSON)       │
│   └─ preview      ── native OBS display bound to a child window    │
└────────────────────────────────────────────────────────────────────┘
          │
          ▼
   libobs (C) + plugins: obs-ffmpeg, obs-x264, NVENC/AMF/QSV,
   win-capture (game/window/display), wasapi, obs-browser (CEF), obs-outputs
```

**Rules**
1. **All libobs calls run on one dedicated runtime thread** (`obs_runtime`). Other code sends messages to it and awaits replies. No libobs calls from Tauri command handlers directly.
2. **The UI holds no authoritative state.** The backend owns state and pushes changes as events. The UI renders and sends intents.
3. **High-frequency data (audio meters, stats) is throttled** to ≤ 30 Hz before it crosses IPC.

## 6. Biggest risks → resolve in Phase 0

1. **Preview rendering inside a Tauri window.** libobs draws its preview into a native window handle (`obs_display`). The webview can't host it directly. The planned approach is a native child window positioned over a placeholder `<div>`, with bounds synced on resize, move, DPI change and layout changes. Streamlabs solves the same problem in Electron. **Fallback:** copy preview frames into a shared texture or buffer and draw them in a WebGL canvas. This costs more CPU, so use it only if the child-window approach fails.
2. **Browser source (CEF) support** in the headless OBS build. Without `obs-browser`, alerts and widgets don't work. Confirm it loads, or build OBS with it.
3. **Game capture on Windows** (`win-capture` hook injection). Confirm it works from a non-OBS host process, with or without anti-cheat games.
4. **Bundle size.** OBS, its plugins and CEF are large. Measure early.

## 7. Repo layout

```
/apps/desktop/            Tauri app
  /src-tauri/             Rust backend crates wired together
  /src/                   Angular UI
/crates/
  obs-runtime/            thread + message loop around libobs-wrapper
  rustlabs-core/          domain model: scenes, sources, outputs, collections
  rustlabs-platforms/     Twitch, YouTube, Kick clients
  rustlabs-import/        OBS + Streamlabs scene collection importers
/obs-dist/                fetched OBS runtime (gitignored), script to download it
/docs/                    ADRs, screenshots, perf results
PLAN.md
```

---

## Phase 0 — Spikes (prove the risky parts first)

- [x] Fetch a headless OBS 32.x build via `libobs-builds`. Write `scripts/fetch-obs` (PowerShell + bash).
- [x] Minimal Rust binary: init libobs, create a scene with a display capture, record 10 s to MP4 with x264
- [x] Same binary: stream to a local RTMP server (`mediamtx`) and confirm playback in VLC
- [x] Spike A, **preview**: in a bare Tauri window, render the OBS preview into a native child window over a placeholder div. Handle resize, DPI change and minimize/restore.
- [x] Spike B, **browser source**: load `obs-browser` and show a live Streamlabs alert-box URL in a scene
- [ ] Spike C, **game capture**: capture a fullscreen game on Windows
- [x] Spike D, **encoders**: list available encoders and confirm NVENC works on an RTX GPU
- [ ] Measure the Streamlabs Desktop baseline (idle RAM, streaming CPU, startup time, install size). Save it to `/docs/perf-baseline.md`.
- [x] Write ADRs for the preview approach and OBS distribution approach

**Exit criteria:** you can record and stream from Rust; preview renders correctly inside a Tauri window; the browser source and game capture work (or there's a documented plan if they don't); baseline numbers are recorded.

## Phase 1 — Core runtime + app skeleton

- [ ] `obs-runtime` crate: dedicated thread, typed command enum, request/response with timeouts, graceful shutdown
- [ ] Startup: resolve OBS data/plugin paths, load modules, reset video (canvas/output resolution, FPS) and audio
- [ ] `tracing` logging with file output, plus libobs log forwarding
- [ ] Tauri v2 + Angular app shell: main window, dark theme, layout with resizable docks
- [ ] `tauri-specta` type generation wired into the Angular build
- [ ] Crash handling: catch panics, write a crash report, offer "restart" on next launch
- [ ] CI: build on Windows and macOS, run `cargo clippy -D warnings`, `cargo test` and `ng test`

**Exit criteria:** the app launches, shows a live preview of one display capture, and shuts down cleanly without leaking OBS objects (check refcounts in debug).

## Phase 2 — Scenes, sources, mixer (the editor)

- [ ] Scenes: create, rename, delete, reorder, duplicate, switch
- [ ] Sources: display capture, window capture, game capture, video capture device (webcam), audio input/output, image, media file, color, text (GDI+/FreeType), browser
- [ ] Source properties UI, generated from libobs property definitions (`obs_properties_t`) so new source types work automatically
- [ ] Transform in preview: select, move, resize, crop (alt-drag), snap to edges and center, lock
- [ ] Ordering, visibility toggle, groups
- [ ] Filters: chroma key, color correction, crop/pad, noise suppression, noise gate, compressor, limiter, gain
- [ ] Audio mixer: per-source volume fader, mute, live meters, monitor/output routing, sync offset
- [ ] Transitions: cut, fade, stinger. Studio mode with separate preview and program.
- [ ] Undo/redo for editor actions (command pattern in `rustlabs-core`)
- [ ] Hotkeys: global hotkeys for scene switch, mute, start/stop stream/record

**Exit criteria:** a streamer can build a typical layout (game + webcam with chroma key + alerts + mic with noise suppression) entirely in the UI. It survives a restart, with everything persisted.

## Phase 3 — Output: stream, record, replay

- [ ] Settings: encoder (auto-pick NVENC > AMF > QSV > x264), bitrate, keyframe interval, preset, resolution/FPS, audio bitrate
- [ ] Custom RTMP/RTMPS/SRT target with server + stream key (key stored in OS keychain)
- [ ] Go live / end stream, with clear states (connecting, live, reconnecting, error) and auto-reconnect
- [ ] Recording to MP4/MKV with remux-to-MP4 on stop. Separate recording encoder optional.
- [ ] Replay buffer with a hotkey to save
- [ ] Stats dock: FPS, dropped/skipped frames, CPU, bitrate, render lag
- [ ] "Auto-configure" wizard: bandwidth test plus encoder selection

**Exit criteria:** a 2-hour 1080p60 NVENC stream to Twitch runs with no dropped frames caused by the app. Recording in parallel works. Phase 0 perf targets are met or the gaps are documented.

## Phase 4 — Platforms + multistream

- [ ] Twitch: OAuth (PKCE, localhost redirect). Set title, category and tags before going live. Fetch the stream key automatically.
- [ ] YouTube: OAuth. Create or select a live broadcast, set title/privacy, bind the stream.
- [ ] Kick: connect via official API if available (**verify current API**), otherwise stream key + server
- [ ] Multistream: several simultaneous outputs from one encode where bitrates match, separate encodes otherwise. Each target has its own status and can be stopped on its own.
- [ ] Vertical/dual output: a second canvas (9:16) with its own scene layout for TikTok/Shorts-style targets. **Spike first:** check OBS 32's multi-canvas support.
- [ ] Go-live dialog: pick targets, edit per-platform metadata, preflight checks (mic live? scene empty?)

**Exit criteria:** one click goes live on Twitch and YouTube at the same time with correct titles, and either one can be stopped without affecting the other.

## Phase 5 — Creator features (the Streamlabs-feel)

- [ ] Chat dock: Twitch chat (IRC/EventSub) and YouTube chat in one feed, with platform badges
- [ ] Events feed: follows, subs, raids, bits, donations (Twitch EventSub + YouTube)
- [ ] Alerts & widgets: one-click "add alert box" that takes a Streamlabs/StreamElements widget URL and creates a sized browser source
- [ ] Scene collection templates: 3 built-in starter themes (Just Chatting, Gameplay, BRB/Starting Soon)
- [ ] Custom dock panels: any URL as a dock
- [ ] Profiles: separate settings sets (e.g., "Twitch 1080p", "Recording only")

**Exit criteria:** a new user can go from install to live, with alerts and chat visible, in under 10 minutes without reading docs.

## Phase 6 — Import, polish, release

- [ ] Import OBS scene collections (`basic/scenes/*.json`) with source type mapping and a report of unsupported items
- [ ] Import Streamlabs scene collections where the format is readable. Log anything unsupported.
- [ ] Load third-party OBS plugins from a plugins folder (same ABI as the bundled OBS version)
- [ ] First-run wizard: import from OBS/Streamlabs or start from a template
- [ ] Auto-updater with signed releases. Release channels: stable, beta.
- [ ] Code signing (Windows Authenticode, macOS notarization)
- [ ] Perf pass: re-measure against the baseline and publish `/docs/perf-results.md`
- [ ] Docs site + README with screenshots, a feature comparison table, and the GPL notice

**Exit criteria:** a public beta on GitHub Releases, and an existing OBS user can import their setup and stream within 5 minutes.

## Phase 7 — Modules (post-1.0)

Each module is optional and disabled by default:
- [ ] **Voice polls ("Jim"):** a local wake word plus Whisper (`whisper-rs`) starts Twitch polls by voice
- [ ] **AI censor:** a configurable output delay (e.g., 5–10 s) with a local speech-to-text + classifier that bleeps audio and blurs regions before the frames reach the encoder
- [ ] **Clip maker:** turn the replay buffer into a vertical clip with auto-captions
- [ ] Plugin API for community modules (WASM or dylib, decide via ADR)

---

## Testing strategy

- **Unit:** `rustlabs-core` domain logic (scene graph, undo/redo, importers) with no OBS needed
- **Integration:** `obs-runtime` tests against headless OBS in CI (record 3 s, check the file exists and is valid with `ffprobe`)
- **E2E:** stream to local `mediamtx` in CI and assert the stream is received
- **UI:** Angular component tests, plus Playwright against the Tauri app for core flows (add source, go live to a mock target)
- **Soak:** a manual 4-hour stream before each release, watching memory growth

## Definition of done (every task)

- Code compiles with no warnings; clippy and lint are clean
- New logic has tests
- No libobs calls outside `obs-runtime`
- User-facing errors are readable (no raw OBS error codes in the UI)
- Checkbox ticked in this file and committed

## Open questions

- [ ] Final product name (working name: RustLabs; trademark/domain check still open)
- [x] Bundle OBS inside the app, or detect and reuse an installed OBS? (Default: bundle.)
- [ ] Does multi-canvas in OBS 32 cover dual output, or does it need a second `obs_view`?
- [ ] Monetization (optional): donations/sponsors only? Paid hosted widgets later? (The app stays GPL either way.)

## Decision log

_Agents: append entries here as `YYYY-MM-DD — decision — reason`._

2026-12-09 — The product name is RustLabs. Crate names are `rustlabs-*`. The workspace folder stays RustLabsOBS. "Streamlabs" and "OBS" stay out of the user-facing name. A trademark and domain check is still open.

2026-12-09 — Bundle OBS 32.1.0. Do not reuse the installed OBS Studio 33.0.1. `libobs-wrapper` 10.0.2 and `libobs-simple` 9.0.1 are ABI-pinned to 32.1.0. See `docs/adr/0001-obs-distribution.md`.

2026-12-09 — The headless runtime is libobs-builds `obs-build-32.1.0` (sha256 `ddf0f46f5a62d42f23703859d6237789eb2b7e2131a019f408fb45d983eb4b75`). `obs-browser`, CEF 127, Qt 6, and `obs-frontend-api` are merged from the official `OBS-Studio-32.1.0-Windows-x64.zip` (sha256 `7c742f250dc1355ca4a7ccfbcd07a1b63f53ea46f4e052bce2426d8d324ee90d`). CEF libraries are hardlinked next to the executable because the Windows loader does not search the plugin directory for their static imports.

2026-12-09 — A 10 second display recording succeeded: `obs_x264`, 1920x1080, 601 frames, duration 10.000 s, 7,446,377 bytes. NVENC recording used `obs_nvenc_h264_tex` (driver NVENC 13.1, AV1 supported) on an RTX 5090.

2026-12-09 — Local RTMP playback was confirmed with ffmpeg and ffprobe, not VLC. VLC is not installed. MediaMTX 1.22.1 received `rtmp://127.0.0.1:1935/live`. The saved sample is 1920x1080 H.264 + AAC, 3.02 s. The stream encoder was NVENC even when software was preferred; the x264 proof is the recording above.

2026-12-09 — The browser source rendered `https://example.com` (`obs-browser` 2.26.8, CEF 127.0.6533.120). No Streamlabs alert-box URL was available; `obs-spike browser --url` accepts one. After a browser source is created, process exit is still 127 (`STATUS_STACK_BUFFER_OVERRUN`) during CEF/Qt teardown on the obs-runtime thread. The file is finalized first. Loading `obs-browser.dll` without creating a source does not crash. Phase 1 must shut CEF down on a thread that pumps Win32 messages. `TerminateProcess` is not the fix.

2026-12-09 — Game capture is implemented (`obs-spike game <query>`) and the checkbox stays open. No fullscreen game was running. The window list showed Prism Launcher, Cursor, Vivaldi, and Medal.

2026-12-09 — The Streamlabs baseline is partial, so that checkbox stays open. Install size of `C:\Program Files\Streamlabs OBS` is 1,150,710,776 bytes. Cold start to a main window was 5.3 s (Streamlabs Desktop 1.18.3). Idle RAM was not captured. Streaming CPU waits until there is a real stream. See `docs/perf-baseline.md`.

2026-12-09 — Preview will be an owned `WS_POPUP` (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`) over the placeholder, not a `WS_CHILD`, because WebView2 airspace covers child windows. Fallback is a shared texture drawn in WebGL. See `docs/adr/0002-preview-window.md`.

2026-12-09 — The preview spike is in `apps/desktop`. The popup follows the placeholder in CSS pixels times the window scale factor, and it hides when the main window is minimized or the placeholder has no size. On this machine the header stayed clear and the preview showed the captured display at 1248×720. Tauri 2.13 needs Rust 1.92 or newer; this machine is on 1.100.1.

2026-12-09 — The section 2 installer target of under 150 MB cannot include CEF. `libcef.dll` alone is about 214 MB. Revisit that target when our own install size is measured.

2026-12-10 — GitHub Actions publishes an unsigned NSIS installer for the current user when a `v*` tag is pushed. A local build of 0.1.0 wrote `RustLabs_0.1.0_x64-setup.exe` at 119 MB, and the script includes `obs.dll` and `libcef.dll`. The installed folder is the uncompressed runtime, about 386 MB. The setup is not code-signed.

2026-12-09 — Source properties come from libobs property metadata (`settings_snapshot_for` / `SettingsSchema::set`). Filters are added with `ObsContext::create_filter` and `apply_filter`. Removing a filter calls `obs_source_filter_remove` and hides it from the list; the wrapper still holds the guard until the source is destroyed. A custom frame-delay filter covers sources that draw their own picture, because the built-in async delay never sees those frames. Transform, crop, and lock use `SceneItemTrait`. Audio meters use `create_volume_meter` and are polled at 10 Hz. Studio logs go to `%LOCALAPPDATA%\RustLabs\logs`.

2026-12-09 — Headphone monitoring and sync offset use `ObsSourceAudioExt`. Live dropped-frame counts come from `ObsOutputStatisticsExt` on the RTMP output and are polled once a second. The wrapper has no `set_name`, so scenes stay under the name they were created with.

2026-12-09 — The editor shell follows the Streamlabs Desktop arrangement: a top tab bar, a centered 16:9 program view, a mini feed, and a bottom dock of scenes, sources, and a horizontal mixer. Go Live sits on the bottom right. The tabs are Editor, Layouts, and Overlays. The other Streamlabs sections are separate products and are not in this app.

2026-12-12 — Linux support is in. The runtime comes from the official OBS 32.1.0 Ubuntu 24.04 `.deb` (same ABI as the pinned Windows build) extracted to `obs-dist/32.1.0`; `scripts/fetch-obs.sh` handles the download and checksum and `LIBOBS_PATH` points cargo at it. The package is used only as a binary distribution, so no OBS source is vendored.

2026-12-12 — The Linux desktop defaults to the X11 (XWayland) backend so the native preview works: an override-redirect X11 popup with child windows for the selection border and handles. `RUSTLABS_LINUX_BACKEND=wayland` opts into PipeWire capture but disables the preview. Linux game capture maps to XComposite/PipeWire window capture because there is no hook injection.

2026-12-12 — Linux packages install the OBS runtime under `/usr/lib/rustlabs-obs` and the binary carries an rpath of `$ORIGIN/../lib/rustlabs-obs`. This keeps libobs, the plugins, the browser/CEF files, and `obs-ffmpeg-mux` together for both the `.deb` and the AppImage. GitHub Actions builds both on `ubuntu-24.04`.
