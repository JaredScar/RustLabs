//! Platform differences in source creation and window discovery.
//!
//! Everything that talks to a platform capture API lives here so `session.rs` can stay
//! about the studio model. Windows uses libobs' DirectShow/DXGI/Game Capture plugins.
//! Linux uses the X11 or PipeWire capture plugins that ship with OBS.

/// A window the capture picker can offer.
#[derive(Debug, Clone)]
pub(crate) struct ListedWindow {
    pub title: String,
    pub product_name: String,
    pub executable: String,
    pub obs_id: String,
    pub pid: u32,
}

#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(target_os = "linux")]
pub(crate) use linux::*;

#[cfg(windows)]
mod windows {
    use std::time::Duration;

    use libobs_simple::sources::windows::{
        GameCaptureSourceBuilder, MonitorCaptureSourceBuilder, ObsDisplayCaptureMethod,
        ObsGameCaptureMode, WindowCaptureSourceBuilder, WindowSearchMode,
    };
    use libobs_wrapper::context::ObsContext;
    use libobs_wrapper::scenes::{ObsSceneRef, SceneItemTrait};
    use libobs_wrapper::sources::ObsSourceBuilder;

    use super::ListedWindow;
    use crate::error::{engine, RuntimeError};

    pub(crate) fn add_display_source(
        context: &mut ObsContext,
        scene: &mut ObsSceneRef,
        name: &str,
    ) -> Result<(), RuntimeError> {
        let monitors = MonitorCaptureSourceBuilder::get_monitors().map_err(engine)?;
        let Some(monitor) = monitors.first() else {
            return Err(RuntimeError::message("No display was found to capture."));
        };
        let item = context
            .source_builder::<MonitorCaptureSourceBuilder, _>(name)
            .map_err(engine)?
            .set_monitor(monitor)
            .set_capture_method(ObsDisplayCaptureMethod::MethodDXGI)
            .add_to_scene(scene)
            .map_err(engine)?;
        item.fit_source_to_screen().map_err(engine).map(|_| ())
    }

    pub(crate) fn add_window_source(
        context: &mut ObsContext,
        scene: &mut ObsSceneRef,
        name: &str,
        window_id: &str,
        game: bool,
    ) -> Result<(), RuntimeError> {
        if game {
            let item = context
                .source_builder::<GameCaptureSourceBuilder, _>(name)
                .map_err(engine)?
                .set_capture_mode(ObsGameCaptureMode::CaptureSpecificWindow)
                .set_window_raw(window_id)
                .add_to_scene(scene)
                .map_err(engine)?;
            item.fit_source_to_screen().map_err(engine).map(|_| ())
        } else {
            let item = context
                .source_builder::<WindowCaptureSourceBuilder, _>(name)
                .map_err(engine)?
                .set_window_raw(window_id)
                .add_to_scene(scene)
                .map_err(engine)?;
            item.fit_source_to_screen().map_err(engine).map(|_| ())
        }
    }

    pub(crate) fn capture_windows(game: bool) -> Result<Vec<ListedWindow>, RuntimeError> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("window-list".into())
            .spawn(move || {
                let looked_up = if game {
                    GameCaptureSourceBuilder::get_windows(WindowSearchMode::ExcludeMinimized)
                } else {
                    WindowCaptureSourceBuilder::get_windows(WindowSearchMode::ExcludeMinimized)
                };
                let result = looked_up.map(|windows| {
                    windows
                        .into_iter()
                        .map(|window| ListedWindow {
                            title: window.title.unwrap_or_default(),
                            product_name: window.product_name.unwrap_or_default(),
                            executable: window.full_exe,
                            obs_id: window.obs_id,
                            pid: window.pid,
                        })
                        .collect::<Vec<_>>()
                });
                let _ = tx.send(result.map_err(|err| err.to_string()));
            })
            .map_err(|err| RuntimeError::message(format!("Couldn't look up windows: {err}")))?;
        match rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(windows)) => Ok(windows),
            Ok(Err(err)) => Err(engine(err)),
            Err(_) => Err(RuntimeError::message(
                "Looking up windows took too long. Try again in a moment.",
            )),
        }
    }

    pub(crate) fn webcam_source() -> (&'static str, &'static str) {
        ("dshow_input", "video_device_id")
    }

    pub(crate) fn text_source_id(context: &ObsContext) -> &'static str {
        if context.source_type("text_gdiplus").ok().flatten().is_some() {
            "text_gdiplus"
        } else {
            "text_ft2_source"
        }
    }

    pub(crate) fn font_face() -> &'static str {
        "Segoe UI"
    }

    pub(crate) fn prepare_runtime_environment() {}
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use libobs_simple::sources::linux::{
        LinuxGeneralScreenCaptureBuilder, LinuxGeneralWindowCaptureBuilder,
    };
    use libobs_wrapper::context::ObsContext;
    use libobs_wrapper::scenes::{ObsSceneRef, SceneItemTrait};
    use libobs_wrapper::sources::ObsSourceBuilder;

    use super::ListedWindow;
    use crate::error::{engine, RuntimeError};

    /// Sentinel window id. Some servers (Wayland) do not let an app enumerate other
    /// windows, so OBS asks the desktop through its portal picker instead.
    const PIPE_PICK_ID: &str = "pipewire";

    pub(crate) fn add_display_source(
        context: &mut ObsContext,
        scene: &mut ObsSceneRef,
        name: &str,
    ) -> Result<(), RuntimeError> {
        let item = context
            .source_builder::<LinuxGeneralScreenCaptureBuilder, _>(name)
            .map_err(engine)?
            .set_show_cursor(false)
            .add_to_scene(scene)
            .map_err(engine)?;
        item.fit_source_to_screen().map_err(engine).map(|_| ())
    }

    pub(crate) fn add_window_source(
        context: &mut ObsContext,
        scene: &mut ObsSceneRef,
        name: &str,
        window_id: &str,
        _game: bool,
    ) -> Result<(), RuntimeError> {
        // Linux has no game-capture hook. XComposite/PipeWire window capture covers the
        // same use case without injecting into the game process.
        let mut builder = context
            .source_builder::<LinuxGeneralWindowCaptureBuilder, _>(name)
            .map_err(engine)?;
        if !window_id.is_empty() && window_id != PIPE_PICK_ID {
            builder = builder.set_capture_window(window_id);
        }
        let item = builder.add_to_scene(scene).map_err(engine)?;
        item.fit_source_to_screen().map_err(engine).map(|_| ())
    }

    pub(crate) fn capture_windows(_game: bool) -> Result<Vec<ListedWindow>, RuntimeError> {
        match list_x11_windows() {
            Ok(windows) if !windows.is_empty() => Ok(windows),
            Ok(_) if wayland_session() => Ok(vec![picker_window()]),
            Ok(_) => Ok(Vec::new()),
            Err(err) => {
                if wayland_session() {
                    Ok(vec![picker_window()])
                } else {
                    Err(err)
                }
            }
        }
    }

    pub(crate) fn webcam_source() -> (&'static str, &'static str) {
        ("v4l2_input", "device_id")
    }

    pub(crate) fn text_source_id(_context: &ObsContext) -> &'static str {
        "text_ft2_source"
    }

    pub(crate) fn font_face() -> &'static str {
        "Sans"
    }

    /// libobs looks for `obs-ffmpeg-mux` in `PATH`, and the bundled runtime lives next
    /// to the executable. Prepend that directory so development builds and AppImages
    /// resolve the helper without a system OBS install.
    pub(crate) fn prepare_runtime_environment() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let Some(dir) = exe.parent() else {
            return;
        };
        let profile = if dir.file_name() == Some(OsStr::new("deps")) {
            dir.parent().unwrap_or(dir)
        } else {
            dir
        };
        let plugins = profile.join("obs-plugins").join("64bit");
        prepend_path("PATH", &[profile, plugins.as_path()]);
        prepend_path("LD_LIBRARY_PATH", &[profile, plugins.as_path()]);

        // Packaged AppImages keep libobs in the multiarch directory. libobs also
        // dlopens libobs-opengl.so by name, so that directory must be on the path.
        if let Some(prefix) = dir.parent() {
            let arch = prefix.join("lib").join(linux_lib_triple());
            if arch.is_dir() {
                prepend_path("LD_LIBRARY_PATH", &[arch.as_path()]);
            }
        }

        // A packaged build keeps the runtime in /usr/lib/rustlabs-obs (or the AppImage
        // equivalent). Make its helper binaries and libraries reachable too.
        if let Some(root) = std::env::var_os("RUSTLABS_OBS_ROOT").map(PathBuf::from) {
            let bin = root.join("bin");
            let plugins = root.join("obs-plugins");
            prepend_path("LD_LIBRARY_PATH", &[root.as_path(), plugins.as_path()]);
            make_executable(&bin.join("obs-ffmpeg-mux"));
            make_executable(&bin.join("obs-nvenc-test"));
        }
        make_executable(&profile.join("obs-ffmpeg-mux"));
        make_executable(&profile.join("obs-nvenc-test"));
    }

    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;

        if let Ok(metadata) = std::fs::metadata(path) {
            let mut permissions = metadata.permissions();
            if permissions.mode() & 0o111 == 0 {
                permissions.set_mode(permissions.mode() | 0o755);
                let _ = std::fs::set_permissions(path, permissions);
            }
        }
    }

    fn prepend_path(variable: &str, entries: &[&Path]) {
        let current = std::env::var_os(variable);
        let paths = entries.iter().map(PathBuf::from).chain(
            current
                .iter()
                .flat_map(|value| std::env::split_paths(value)),
        );
        if let Ok(joined) = std::env::join_paths(paths) {
            std::env::set_var(variable, joined);
        }
    }

    fn wayland_session() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|value| value == "wayland")
    }

    fn linux_lib_triple() -> &'static str {
        match std::env::consts::ARCH {
            "aarch64" => "aarch64-linux-gnu",
            "arm" => "arm-linux-gnueabihf",
            _ => "x86_64-linux-gnu",
        }
    }

    fn picker_window() -> ListedWindow {
        ListedWindow {
            title: "Pick a window (PipeWire)".to_string(),
            product_name: String::new(),
            executable: String::new(),
            obs_id: PIPE_PICK_ID.to_string(),
            pid: 0,
        }
    }

    fn list_x11_windows() -> Result<Vec<ListedWindow>, RuntimeError> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState, Window};

        let (conn, screen_num) = x11rb::connect(None).map_err(|err| {
            RuntimeError::message(format!("Couldn't reach the X11 display: {err}"))
        })?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;

        let intern = |name: &str| -> Result<u32, RuntimeError> {
            conn.intern_atom(false, name.as_bytes())
                .map_err(|err| RuntimeError::message(err.to_string()))?
                .reply()
                .map(|reply| reply.atom)
                .map_err(|err| RuntimeError::message(err.to_string()))
        };

        let client_list = intern("_NET_CLIENT_LIST")?;
        let net_wm_name = intern("_NET_WM_NAME")?;
        let utf8 = intern("UTF8_STRING")?;
        let pid_atom = intern("_NET_WM_PID")?;
        let wm_class = intern("WM_CLASS")?;

        let mut ids: Vec<Window> = Vec::new();
        if let Ok(reply) = conn.get_property(false, root, client_list, AtomEnum::WINDOW, 0, 4096) {
            if let Ok(reply) = reply.reply() {
                if let Some(values) = reply.value32() {
                    ids.extend(values.take(512));
                }
            }
        }
        if ids.is_empty() {
            if let Ok(cookie) = conn.query_tree(root) {
                if let Ok(tree) = cookie.reply() {
                    ids.extend(tree.children.into_iter().take(512));
                }
            }
        }

        let own_pid = std::process::id();
        let mut windows = Vec::new();
        for window in ids {
            let Ok(attributes) = conn.get_window_attributes(window).map_err(|_| ()) else {
                continue;
            };
            let Ok(attributes) = attributes.reply() else {
                continue;
            };
            if attributes.map_state != MapState::VIEWABLE {
                continue;
            }
            let title = text_property(&conn, window, net_wm_name, utf8)
                .or_else(|| {
                    text_property(
                        &conn,
                        window,
                        AtomEnum::WM_NAME.into(),
                        AtomEnum::STRING.into(),
                    )
                })
                .unwrap_or_default();
            if title.trim().is_empty() {
                continue;
            }
            let pid = cardinal_property(&conn, window, pid_atom).unwrap_or(0);
            if pid != 0 && pid == own_pid {
                continue;
            }
            let class = text_property(&conn, window, wm_class, AtomEnum::STRING.into())
                .map(|value| value.replace('\0', " ").trim().to_string())
                .unwrap_or_default();
            let executable = if pid != 0 {
                std::fs::read_link(format!("/proc/{pid}/exe"))
                    .map(|path| path.display().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            windows.push(ListedWindow {
                title,
                product_name: class,
                executable,
                obs_id: window.to_string(),
                pid,
            });
        }
        // Keep the picker deterministic and avoid duplicates from a compositor that
        // lists a window twice.
        windows.sort_by(|a, b| a.title.cmp(&b.title));
        windows.dedup_by(|a, b| a.obs_id == b.obs_id);
        Ok(windows)
    }

    fn text_property(
        conn: &x11rb::rust_connection::RustConnection,
        window: u32,
        property: u32,
        type_: u32,
    ) -> Option<String> {
        use x11rb::protocol::xproto::ConnectionExt;

        let reply = conn
            .get_property(false, window, property, type_, 0, 8192)
            .ok()?
            .reply()
            .ok()?;
        if reply.value.is_empty() {
            return None;
        }
        Some(String::from_utf8_lossy(&reply.value).to_string())
    }

    fn cardinal_property(
        conn: &x11rb::rust_connection::RustConnection,
        window: u32,
        property: u32,
    ) -> Option<u32> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

        let reply = conn
            .get_property(false, window, property, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let value = reply.value32()?.next();
        value
    }
}
