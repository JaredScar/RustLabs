//! Linux preview window.
//!
//! libobs renders into a native X11 window. WebKitGTK does not have WebView2's airspace
//! problem, so an override-redirect popup can sit over the placeholder in the Tauri window.
//! The selection border is made from small child windows because OBS redraws the parent
//! every frame. Wayland has no portable way to position a native popup, so the preview is
//! disabled there (the rest of the studio still works).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use obs_runtime::PreviewFrame;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, GrabMode, PropMode,
    StackMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
use x11rb::CURRENT_TIME;

type PointerHook = Box<dyn Fn(f32, f32, u8, f32, f32) + Send + Sync>;

const BORDER: i32 = 2;
const HANDLE: i32 = 10;
const MINT: u32 = 0x0084_dc3d;
const WHITE: u32 = 0x00ff_ffff;
const BLACK: u32 = 0x0000_0000;

static POINTER: Mutex<Option<PointerHook>> = Mutex::new(None);
static FRAME: Mutex<Option<Arc<Mutex<PreviewFrame>>>> = Mutex::new(None);
static GEOMETRY: Mutex<Geometry> = Mutex::new(Geometry {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
    visible: false,
});
static GRABBING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug)]
struct Geometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    visible: bool,
}

#[derive(Clone, Copy)]
pub struct CssRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub struct Placement {
    pub hwnd: isize,
    pub width: u32,
    pub height: u32,
    pub visible: bool,
    pub changed: bool,
}

/// Owned popup that sits over the webview placeholder. OBS draws into this X11 window.
pub struct PreviewPopup {
    conn: Option<Arc<RustConnection>>,
    preview: Window,
    _chrome: Vec<Window>,
    stop: Arc<AtomicBool>,
    watcher: Option<JoinHandle<()>>,
    css: Option<CssRect>,
    applied: Option<(u32, u32, bool)>,
}

impl PreviewPopup {
    pub fn create(_owner: isize) -> Result<Self, String> {
        if wayland_backend() {
            tracing::info!(
                "Wayland backend selected; the native preview is only available on X11. \
                 Set RUSTLABS_LINUX_BACKEND=x11 to use XWayland."
            );
            return Ok(Self::stub());
        }

        match create_x11() {
            Ok(popup) => Ok(popup),
            Err(err) => {
                tracing::warn!(%err, "the X11 preview is unavailable; the studio keeps running");
                Ok(Self::stub())
            }
        }
    }

    fn stub() -> Self {
        Self {
            conn: None,
            preview: 0,
            _chrome: Vec::new(),
            stop: Arc::new(AtomicBool::new(true)),
            watcher: None,
            css: None,
            applied: None,
        }
    }

    pub fn watch_frame(&self, frame: Arc<Mutex<PreviewFrame>>) {
        *FRAME.lock().expect("preview frame") = Some(frame);
    }

    pub fn on_pointer(&self, handler: PointerHook) {
        *POINTER.lock().expect("preview pointer hook") = Some(handler);
    }

    pub fn set_css(&mut self, css: CssRect) {
        self.css = Some(css);
    }

    /// Moves the popup to the placeholder. `scale` converts CSS pixels to physical pixels.
    /// `origin` is the physical top-left of the Tauri window's client area.
    pub fn place(
        &mut self,
        _owner: isize,
        scale: f64,
        origin_x: i32,
        origin_y: i32,
        minimized: bool,
    ) -> Placement {
        let Some(conn) = self.conn.as_ref() else {
            return Placement {
                hwnd: 0,
                width: 0,
                height: 0,
                visible: false,
                changed: false,
            };
        };
        let Some(css) = self.css else {
            return Placement {
                hwnd: self.preview as isize,
                width: 0,
                height: 0,
                visible: false,
                changed: false,
            };
        };
        let width = (css.width * scale).round().max(0.0) as u32;
        let height = (css.height * scale).round().max(0.0) as u32;
        let visible = !minimized && width > 1 && height > 1;
        let x = origin_x + (css.x * scale).round() as i32;
        let y = origin_y + (css.y * scale).round() as i32;

        if visible {
            let _ = conn.configure_window(
                self.preview,
                &ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(width)
                    .height(height),
            );
            let _ = conn.map_window(self.preview);
            let _ = conn.configure_window(
                self.preview,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            );
        } else {
            let _ = conn.unmap_window(self.preview);
        }
        let _ = conn.flush();

        if let Ok(mut geometry) = GEOMETRY.lock() {
            *geometry = Geometry {
                x,
                y,
                width,
                height,
                visible,
            };
        }

        let next = (width, height, visible);
        let changed = self.applied != Some(next);
        self.applied = Some(next);
        Placement {
            hwnd: self.preview as isize,
            width,
            height,
            visible,
            changed,
        }
    }
}

impl Drop for PreviewPopup {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if let Some(conn) = self.conn.as_ref() {
            if self.preview != 0 {
                let _ = conn.destroy_window(self.preview);
            }
            let _ = conn.flush();
        }
    }
}

fn wayland_backend() -> bool {
    std::env::var("RUSTLABS_LINUX_BACKEND").is_ok_and(|value| value == "wayland")
}

fn create_x11() -> Result<PreviewPopup, String> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|err| format!("could not open the X11 display: {err}"))?;
    let conn = Arc::new(conn);
    let screen = &conn.setup().roots[screen_num];
    let preview = conn
        .generate_id()
        .map_err(|err| format!("no X11 window id: {err}"))?;
    let aux = CreateWindowAux::new()
        .background_pixel(BLACK)
        .override_redirect(1u32)
        .event_mask(
            EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::EXPOSURE,
        );
    conn.create_window(
        screen.root_depth,
        preview,
        screen.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &aux,
    )
    .map_err(|err| format!("could not create the preview window: {err}"))?
    .check()
    .map_err(|err| format!("could not create the preview window: {err}"))?;
    conn.change_property8(
        PropMode::REPLACE,
        preview,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"RustLabs preview",
    )
    .map_err(|err| format!("could not name the preview window: {err}"))?;

    let mut chrome = Vec::with_capacity(12);
    for (index, color) in [
        (0, MINT),
        (1, MINT),
        (2, MINT),
        (3, MINT),
        (4, WHITE),
        (5, WHITE),
        (6, WHITE),
        (7, WHITE),
        (8, WHITE),
        (9, WHITE),
        (10, WHITE),
        (11, WHITE),
    ] {
        let _ = index;
        let window = conn
            .generate_id()
            .map_err(|err| format!("no X11 window id: {err}"))?;
        let aux = CreateWindowAux::new()
            .background_pixel(color)
            .override_redirect(1u32)
            .event_mask(
                EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
            );
        conn.create_window(
            0,
            window,
            preview,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &aux,
        )
        .map_err(|err| format!("could not create the selection chrome: {err}"))?
        .check()
        .map_err(|err| format!("could not create the selection chrome: {err}"))?;
        chrome.push(window);
    }
    let _ = conn.flush();

    let stop = Arc::new(AtomicBool::new(false));
    let watcher = spawn_watcher(conn.clone(), chrome.clone(), stop.clone());

    Ok(PreviewPopup {
        conn: Some(conn),
        preview,
        _chrome: chrome,
        stop,
        watcher,
        css: None,
        applied: None,
    })
}

fn spawn_watcher(
    conn: Arc<RustConnection>,
    chrome: Vec<Window>,
    stop: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let result = thread::Builder::new()
        .name("preview-x11".into())
        .spawn(move || {
            let mut previous: Vec<(i32, i32, u32, u32, bool)> = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                loop {
                    match conn.poll_for_event() {
                        Ok(Some(event)) => handle_event(&conn, event),
                        Ok(None) => break,
                        Err(err) => {
                            tracing::warn!(%err, "preview event loop stopped");
                            return;
                        }
                    }
                }
                update_chrome(&conn, &chrome, &mut previous);
                let _ = conn.flush();
                thread::sleep(Duration::from_millis(16));
            }
        });
    match result {
        Ok(handle) => Some(handle),
        Err(err) => {
            tracing::warn!(%err, "could not start the preview event loop");
            None
        }
    }
}

fn update_chrome(
    conn: &RustConnection,
    chrome: &[Window],
    previous: &mut Vec<(i32, i32, u32, u32, bool)>,
) {
    let geometry = GEOMETRY
        .lock()
        .map(|geometry| *geometry)
        .unwrap_or(Geometry {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            visible: false,
        });
    let frame = FRAME
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .map(|frame| {
            frame
                .lock()
                .map(|frame| frame.clone())
                .unwrap_or_else(|err| err.into_inner().clone())
        })
        .unwrap_or_else(PreviewFrame::hidden);

    let mut rects = vec![(0, 0, 0, 0, false); chrome.len()];
    if geometry.visible
        && geometry.width > 1
        && geometry.height > 1
        && frame.shown
        && frame.width > 0.0
        && frame.height > 0.0
    {
        let width = geometry.width as f32;
        let height = geometry.height as f32;
        let left = (frame.x * width).round() as i32;
        let top = (frame.y * height).round() as i32;
        let right = ((frame.x + frame.width) * width).round() as i32;
        let bottom = ((frame.y + frame.height) * height).round() as i32;
        let box_width = (right - left).max(BORDER);
        let box_height = (bottom - top).max(BORDER);

        rects[0] = (left, top, box_width as u32, BORDER as u32, true);
        rects[1] = (
            left,
            top + box_height - BORDER,
            box_width as u32,
            BORDER as u32,
            true,
        );
        rects[2] = (left, top, BORDER as u32, box_height as u32, true);
        rects[3] = (
            left + box_width - BORDER,
            top,
            BORDER as u32,
            box_height as u32,
            true,
        );

        let points = [
            (left, top),
            ((left + right) / 2, top),
            (right, top),
            (right, (top + bottom) / 2),
            (right, bottom),
            ((left + right) / 2, bottom),
            (left, bottom),
            (left, (top + bottom) / 2),
        ];
        for (index, (x, y)) in points.into_iter().enumerate() {
            let x = (x - HANDLE / 2).clamp(0, (geometry.width as i32 - HANDLE).max(0));
            let y = (y - HANDLE / 2).clamp(0, (geometry.height as i32 - HANDLE).max(0));
            rects[4 + index] = (x, y, HANDLE as u32, HANDLE as u32, true);
        }
    }

    for (index, window) in chrome.iter().enumerate() {
        let next = rects[index];
        if previous.get(index) == Some(&next) {
            continue;
        }
        let (x, y, width, height, visible) = next;
        let _ = conn.configure_window(
            *window,
            &ConfigureWindowAux::new()
                .x(x)
                .y(y)
                .width(width.max(1))
                .height(height.max(1)),
        );
        if visible {
            let _ = conn.map_window(*window);
        } else {
            let _ = conn.unmap_window(*window);
        }
    }
    previous.clear();
    previous.extend(rects);
}

fn handle_event(conn: &RustConnection, event: Event) {
    match event {
        Event::ButtonPress(event) if event.detail == 1 => {
            GRABBING.store(true, Ordering::Relaxed);
            let _ = conn.grab_pointer(
                true,
                event.event,
                EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                0u32,
                0u32,
                CURRENT_TIME,
            );
            dispatch(event.root_x as f64, event.root_y as f64, 0);
        }
        Event::MotionNotify(event) if GRABBING.load(Ordering::Relaxed) => {
            dispatch(event.root_x as f64, event.root_y as f64, 1);
        }
        Event::ButtonRelease(event) if event.detail == 1 => {
            dispatch(event.root_x as f64, event.root_y as f64, 2);
            GRABBING.store(false, Ordering::Relaxed);
            let _ = conn.ungrab_pointer(CURRENT_TIME);
        }
        _ => {}
    }
}

fn dispatch(root_x: f64, root_y: f64, phase: u8) {
    let geometry = match GEOMETRY.lock() {
        Ok(geometry) => *geometry,
        Err(_) => return,
    };
    if !geometry.visible || geometry.width == 0 || geometry.height == 0 {
        return;
    }
    let x = ((root_x - f64::from(geometry.x)) / f64::from(geometry.width)).clamp(0.0, 1.0) as f32;
    let y = ((root_y - f64::from(geometry.y)) / f64::from(geometry.height)).clamp(0.0, 1.0) as f32;
    if let Ok(hook) = POINTER.lock() {
        if let Some(handler) = hook.as_ref() {
            handler(x, y, phase, geometry.width as f32, geometry.height as f32);
        }
    }
}
