#[cfg(windows)]
mod preview;
#[cfg(target_os = "linux")]
#[path = "preview_linux.rs"]
mod preview;

use std::sync::Mutex;
use std::time::Duration;

use obs_runtime::{ObsRuntime, RuntimeConfig, SourceTransform, StreamSettings};
use preview::{CssRect, Placement, PreviewPopup};
use tauri::{AppHandle, Manager, State, WindowEvent};

struct AppState {
    runtime: ObsRuntime,
    owner: isize,
    preview: Mutex<PreviewPopup>,
}

#[tauri::command]
fn set_preview_bounds(
    app: AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let app_for_ui = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(place_bounds(&app_for_ui, x, y, width, height));
    })
    .map_err(|err| err.to_string())?;
    let placement = rx
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| "The preview window didn't respond.".to_string())??;
    push_preview(&app, placement)
}

#[tauri::command]
fn studio_snapshot(state: State<AppState>) -> Result<obs_runtime::StudioSnapshot, String> {
    state
        .runtime
        .studio_snapshot()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_source_visible(state: State<AppState>, name: String, visible: bool) -> Result<(), String> {
    state
        .runtime
        .set_source_visible(&name, visible)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn start_recording(state: State<AppState>) -> Result<String, String> {
    state
        .runtime
        .start_studio_recording()
        .map(|info| info.path.display().to_string())
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn stop_recording(state: State<AppState>) -> Result<(), String> {
    state
        .runtime
        .stop_recording()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn start_stream(
    state: State<AppState>,
    server: String,
    key: String,
    bitrate: u32,
) -> Result<(), String> {
    state
        .runtime
        .start_display_stream(StreamSettings {
            server: &server,
            key: &key,
            video_bitrate_kbps: bitrate.clamp(500, 51_200),
            prefer_hardware: true,
        })
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn source_inspector(
    state: State<AppState>,
    name: String,
) -> Result<obs_runtime::SourceInspector, String> {
    state
        .runtime
        .source_inspector(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_source_field(
    state: State<AppState>,
    name: String,
    field: String,
    value: String,
) -> Result<(), String> {
    state
        .runtime
        .set_source_field(&name, &field, &value)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn focus_source(state: State<AppState>, name: String) -> Result<u64, String> {
    state
        .runtime
        .focus_source(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn preview_selection(state: State<AppState>) -> (u64, String, bool) {
    state.runtime.selection()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn set_source_transform(
    state: State<AppState>,
    name: String,
    x: f32,
    y: f32,
    scale_x: f32,
    scale_y: f32,
    rotation: f32,
    crop_left: i32,
    crop_top: i32,
    crop_right: i32,
    crop_bottom: i32,
    locked: bool,
) -> Result<(), String> {
    state
        .runtime
        .set_source_transform(
            &name,
            SourceTransform {
                x,
                y,
                scale_x,
                scale_y,
                rotation,
                crop_left,
                crop_top,
                crop_right,
                crop_bottom,
                locked,
            },
        )
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn add_source_filter(
    state: State<AppState>,
    name: String,
    filter_id: String,
) -> Result<String, String> {
    state
        .runtime
        .add_source_filter(&name, &filter_id)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn remove_source_filter(
    state: State<AppState>,
    name: String,
    filter_name: String,
) -> Result<(), String> {
    state
        .runtime
        .remove_source_filter(&name, &filter_name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_filter_field(
    state: State<AppState>,
    name: String,
    filter_name: String,
    field: String,
    value: String,
) -> Result<(), String> {
    state
        .runtime
        .set_filter_field(&name, &filter_name, &field, &value)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn audio_levels(state: State<AppState>) -> Result<Vec<obs_runtime::AudioLevel>, String> {
    state.runtime.audio_levels().map_err(|err| err.to_string())
}

#[tauri::command]
fn undo(state: State<AppState>) -> Result<(), String> {
    state.runtime.undo().map_err(|err| err.to_string())
}

#[tauri::command]
fn redo(state: State<AppState>) -> Result<(), String> {
    state.runtime.redo().map_err(|err| err.to_string())
}

#[tauri::command]
fn stop_stream(state: State<AppState>) -> Result<(), String> {
    state.runtime.stop_stream().map_err(|err| err.to_string())
}

#[tauri::command]
fn create_scene(state: State<AppState>, name: String) -> Result<(), String> {
    state
        .runtime
        .create_scene(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn switch_scene(state: State<AppState>, name: String) -> Result<(), String> {
    state
        .runtime
        .switch_scene(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_studio_mode(state: State<AppState>, enabled: bool) -> Result<(), String> {
    state
        .runtime
        .set_studio_mode(enabled)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn cut_to_program(state: State<AppState>) -> Result<(), String> {
    state
        .runtime
        .cut_to_program()
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_source_locked(state: State<AppState>, name: String, locked: bool) -> Result<(), String> {
    state
        .runtime
        .set_source_locked(&name, locked)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn test_overlay(state: State<AppState>) -> Result<(), String> {
    state.runtime.test_overlay().map_err(|err| err.to_string())
}

#[tauri::command]
fn delete_scene(state: State<AppState>, name: String) -> Result<(), String> {
    state
        .runtime
        .delete_scene(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn duplicate_scene(state: State<AppState>, name: String) -> Result<(), String> {
    state
        .runtime
        .duplicate_scene(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn add_source(
    state: State<'_, AppState>,
    kind: String,
    name: String,
    detail: String,
) -> Result<(), String> {
    // The future is polled off the UI thread. Game and window capture look up
    // windows with SendMessage, which deadlocks if the UI thread is waiting.
    state
        .runtime
        .add_source(&kind, &name, &detail)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn remove_source(state: State<AppState>, name: String) -> Result<(), String> {
    state
        .runtime
        .remove_source(&name)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn list_windows() -> Result<Vec<String>, String> {
    lookup_windows(false).await
}

#[tauri::command]
async fn list_games() -> Result<Vec<String>, String> {
    lookup_windows(true).await
}

async fn lookup_windows(game: bool) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || obs_runtime::capture_titles(game))
        .await
        .map_err(|_| "Couldn't look up windows.".to_string())?
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn move_source(state: State<AppState>, name: String, direction: String) -> Result<(), String> {
    state
        .runtime
        .move_source(&name, &direction)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn place_source(state: State<AppState>, name: String, placement: String) -> Result<(), String> {
    state
        .runtime
        .place_source(&name, &placement)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn apply_template(state: State<AppState>, template: String) -> Result<(), String> {
    state
        .runtime
        .apply_template(&template)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_audio_muted(state: State<AppState>, name: String, muted: bool) -> Result<(), String> {
    state
        .runtime
        .set_audio_muted(&name, muted)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_audio_volume(state: State<AppState>, name: String, volume: f32) -> Result<(), String> {
    state
        .runtime
        .set_audio_volume(&name, volume)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_audio_monitor(state: State<AppState>, name: String, mode: String) -> Result<(), String> {
    state
        .runtime
        .set_audio_monitor(&name, &mode)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn set_audio_sync(state: State<AppState>, name: String, sync_ms: i32) -> Result<(), String> {
    state
        .runtime
        .set_audio_sync(&name, sync_ms)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn studio_health(state: State<AppState>) -> Result<obs_runtime::StudioHealth, String> {
    state.runtime.studio_health().map_err(|err| err.to_string())
}

#[tauri::command]
fn set_overlay_url(state: State<AppState>, url: String) -> Result<(), String> {
    state
        .runtime
        .set_overlay_url(&url)
        .map_err(|err| err.to_string())
}

#[cfg(target_os = "linux")]
fn point_obs_at_bundled_runtime(app: &tauri::App) {
    let mut candidates = Vec::new();
    if let Some(appdir) = std::env::var_os("APPDIR") {
        candidates.push(std::path::PathBuf::from(&appdir).join("usr/lib/rustlabs-obs"));
        candidates.push(std::path::PathBuf::from(appdir).join("usr/share/rustlabs-obs"));
    }
    candidates.push(std::path::PathBuf::from("/usr/lib/rustlabs-obs"));
    candidates.push(std::path::PathBuf::from("/usr/share/rustlabs-obs"));
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.join("obs-dist/32.1.0"));
        candidates.push(resource_dir);
    }
    for candidate in candidates {
        if candidate.join("share/libobs").is_dir() || candidate.join("share/obs/libobs").is_dir() {
            std::env::set_var("RUSTLABS_OBS_ROOT", &candidate);
            tracing::info!(path = %candidate.display(), "using the bundled OBS runtime");
            return;
        }
    }
}

/// Linux defaults to X11, including XWayland on a Wayland desktop. That keeps the native
/// preview and XComposite window capture usable. Set `RUSTLABS_LINUX_BACKEND=wayland` to
/// opt into PipeWire capture; the preview is then unavailable.
pub fn configure_linux_backend() {
    #[cfg(target_os = "linux")]
    {
        let requested = std::env::var("RUSTLABS_LINUX_BACKEND").unwrap_or_else(|_| "x11".into());
        if requested != "wayland" && std::env::var_os("DISPLAY").is_some() {
            std::env::set_var("GDK_BACKEND", "x11");
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("XDG_SESSION_TYPE", "x11");
        }
    }
}

#[cfg(target_os = "linux")]
fn install_appimage_desktop_entry(_app: &tauri::App) {
    use std::path::PathBuf;

    // Running an AppImage directly does not register its .desktop file. Cinnamon
    // and similar panels group windows through that file, so without it the
    // RustLabs window gets a generic icon even though _NET_WM_ICON is set.
    let Some(appimage) = std::env::var_os("APPIMAGE") else {
        return;
    };
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    let apps = data_home.join("applications");
    let icons = data_home.join("icons/hicolor/256x256/apps");
    if std::fs::create_dir_all(&apps).is_err() || std::fs::create_dir_all(&icons).is_err() {
        return;
    }

    let icon = icons.join("rustlabs-desktop.png");
    if std::fs::write(&icon, include_bytes!("../icons/icon.png")).is_err() {
        return;
    }

    let exec = appimage
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let entry = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=RustLabs\n\
         Comment=Linux streaming studio\n\
         Exec=\"{exec}\" %U\n\
         Icon={}\n\
         Terminal=false\n\
         StartupWMClass=rustlabs-desktop\n\
         Categories=AudioVideo;Video;\n",
        icon.display()
    );
    let path = apps.join("rustlabs-desktop.desktop");
    if std::fs::write(&path, entry).is_ok() {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps)
            .status();
    }
}

pub fn run() {
    configure_linux_backend();
    init_logging();

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            set_preview_bounds,
            set_overlay_url,
            studio_snapshot,
            set_source_visible,
            start_recording,
            stop_recording,
            start_stream,
            stop_stream,
            create_scene,
            switch_scene,
            set_studio_mode,
            cut_to_program,
            set_source_locked,
            test_overlay,
            delete_scene,
            duplicate_scene,
            add_source,
            remove_source,
            list_windows,
            list_games,
            set_audio_muted,
            set_audio_volume,
            set_audio_monitor,
            set_audio_sync,
            studio_health,
            move_source,
            place_source,
            apply_template,
            source_inspector,
            set_source_field,
            set_source_transform,
            focus_source,
            preview_selection,
            add_source_filter,
            remove_source_filter,
            set_filter_field,
            audio_levels,
            undo,
            redo
        ])
        .setup(|app| {
            #[cfg(target_os = "linux")]
            point_obs_at_bundled_runtime(app);

            let runtime = ObsRuntime::start(RuntimeConfig::default())?;
            let window = app
                .get_webview_window("main")
                .ok_or("The main window is missing.")?;
            #[cfg(windows)]
            let owner = {
                let owner = window.hwnd().map_err(|err| err.to_string())?;
                owner.0 as isize
            };
            // The Linux preview owns an X11 popup and positions it from the window origin.
            #[cfg(target_os = "linux")]
            let owner = 0isize;
            let popup = PreviewPopup::create(owner)?;
            #[cfg(target_os = "linux")]
            install_appimage_desktop_entry(app);
            popup.watch_frame(runtime.preview_frame());
            popup.on_pointer(runtime.pointer_bridge());
            app.manage(AppState {
                runtime,
                owner,
                preview: Mutex::new(popup),
            });

            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if matches!(
                    event,
                    WindowEvent::Moved(_)
                        | WindowEvent::Resized(_)
                        | WindowEvent::ScaleFactorChanged { .. }
                        | WindowEvent::Focused(_)
                ) {
                    reapply(&handle);
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("RustLabs failed to start");
}

fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let log_dir = obs_runtime::data_dir().join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let file = tracing_appender::rolling::daily(log_dir, "rustlabs.log");
    let (writer, guard) = tracing_appender::non_blocking(file);
    std::mem::forget(guard);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,libobs=info".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer),
        )
        .init();
}

fn place_bounds(
    app: &AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<Placement, String> {
    let state = app.state::<AppState>();
    let window = app
        .get_webview_window("main")
        .ok_or("The main window is missing.")?;
    let scale = window.scale_factor().map_err(|err| err.to_string())?;
    let minimized = window.is_minimized().unwrap_or(false);
    let origin = window
        .inner_position()
        .map(|position| (position.x, position.y))
        .unwrap_or((0, 0));
    let mut preview = state
        .preview
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    preview.set_css(CssRect {
        x,
        y,
        width,
        height,
    });
    Ok(preview.place(state.owner, scale, origin.0, origin.1, minimized))
}

fn reapply(app: &AppHandle) {
    let Ok(placement) = place_current(app) else {
        return;
    };
    if let Err(err) = push_preview(app, placement) {
        tracing::warn!(%err, "preview follow failed");
    }
}

fn place_current(app: &AppHandle) -> Result<Placement, String> {
    let state = app.state::<AppState>();
    let window = app
        .get_webview_window("main")
        .ok_or("The main window is missing.")?;
    let scale = window.scale_factor().map_err(|err| err.to_string())?;
    let minimized = window.is_minimized().unwrap_or(false);
    let origin = window
        .inner_position()
        .map(|position| (position.x, position.y))
        .unwrap_or((0, 0));
    let mut preview = state
        .preview
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(preview.place(state.owner, scale, origin.0, origin.1, minimized))
}

fn push_preview(app: &AppHandle, placement: Placement) -> Result<(), String> {
    if !placement.changed {
        return Ok(());
    }
    let state: State<AppState> = app.state();
    state
        .runtime
        .update_preview(
            placement.hwnd,
            placement.width,
            placement.height,
            placement.visible,
        )
        .map_err(|err| err.to_string())
}
