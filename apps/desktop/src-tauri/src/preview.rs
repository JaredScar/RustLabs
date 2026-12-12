use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use obs_runtime::PreviewFrame;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
    GetStockObject, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLACK_BRUSH, BLENDFUNCTION, DIB_RGB_COLORS, HBRUSH, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowRect, IsIconic,
    KillTimer, LoadCursorW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOP, IDC_ARROW, IDC_SIZEALL, IDC_SIZENESW,
    IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, ULW_ALPHA, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETCURSOR, WM_TIMER,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

type PointerHook = Box<dyn Fn(f32, f32, u8, f32, f32) + Send + Sync>;

static POINTER: Mutex<Option<PointerHook>> = Mutex::new(None);
static FRAME: Mutex<Option<Arc<Mutex<PreviewFrame>>>> = Mutex::new(None);
static PAINTED: Mutex<(u64, i32, i32)> = Mutex::new((u64::MAX, 0, 0));
static ULW_LOGGED: AtomicBool = AtomicBool::new(false);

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

/// Owned popup that sits over the webview placeholder. OBS draws into this HWND.
/// The handle is stored as `isize` so the app state can cross Tauri's threads.
pub struct PreviewPopup {
    hwnd: isize,
    chrome: isize,
    css: Option<CssRect>,
    applied: Option<(u32, u32, bool)>,
}

impl PreviewPopup {
    pub fn create(owner: isize) -> Result<Self, String> {
        register_class();
        let instance = unsafe { GetModuleHandleW(None) }.map_err(|err| err.to_string())?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("RustLabsPreview"),
                w!("RustLabs preview"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(as_hwnd(owner)),
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|err| format!("Couldn't create the preview window: {err}"))?;
        let chrome = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("RustLabsChrome"),
                w!("RustLabs chrome"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(hwnd),
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|err| format!("Couldn't create the selection frame: {err}"))?;
        Ok(Self {
            hwnd: hwnd.0 as isize,
            chrome: chrome.0 as isize,
            css: None,
            applied: None,
        })
    }

    pub fn watch_frame(&self, frame: Arc<Mutex<PreviewFrame>>) {
        *FRAME.lock().expect("preview frame") = Some(frame);
        unsafe {
            let _ = SetTimer(Some(as_hwnd(self.chrome)), 1, 33, None);
        }
    }

    pub fn on_pointer(&self, handler: PointerHook) {
        *POINTER.lock().expect("preview pointer hook") = Some(handler);
    }

    pub fn set_css(&mut self, css: CssRect) {
        self.css = Some(css);
    }

    /// Moves the popup to the placeholder. `scale` converts CSS pixels to physical pixels.
    /// `origin` and `minimized` are supplied by the Linux window; Windows derives them
    /// from the owner handle itself.
    pub fn place(
        &mut self,
        owner: isize,
        scale: f64,
        _origin_x: i32,
        _origin_y: i32,
        _minimized: bool,
    ) -> Placement {
        let hwnd = self.hwnd;
        let Some(css) = self.css else {
            return Placement {
                hwnd,
                width: 0,
                height: 0,
                visible: false,
                changed: false,
            };
        };
        let width = (css.width * scale).round().max(0.0) as u32;
        let height = (css.height * scale).round().max(0.0) as u32;
        let iconic = unsafe { IsIconic(as_hwnd(owner)).as_bool() };
        let visible = !iconic && width > 0 && height > 0;
        if visible {
            let mut origin = POINT {
                x: (css.x * scale).round() as i32,
                y: (css.y * scale).round() as i32,
            };
            unsafe {
                let _ = ClientToScreen(as_hwnd(owner), &mut origin);
                let _ = SetWindowPos(
                    as_hwnd(self.hwnd),
                    Some(HWND_TOP),
                    origin.x,
                    origin.y,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = SetWindowPos(
                    as_hwnd(self.chrome),
                    Some(HWND_TOP),
                    origin.x,
                    origin.y,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        } else {
            unsafe {
                let _ = ShowWindow(as_hwnd(self.hwnd), SW_HIDE);
                let _ = ShowWindow(as_hwnd(self.chrome), SW_HIDE);
            }
        }
        let next = (width, height, visible);
        let changed = self.applied != Some(next);
        self.applied = Some(next);
        Placement {
            hwnd,
            width,
            height,
            visible,
            changed,
        }
    }
}

impl Drop for PreviewPopup {
    fn drop(&mut self) {
        unsafe {
            if self.chrome != 0 {
                let _ = KillTimer(Some(as_hwnd(self.chrome)), 1);
                let _ = DestroyWindow(as_hwnd(self.chrome));
            }
            if self.hwnd != 0 {
                let _ = DestroyWindow(as_hwnd(self.hwnd));
            }
        }
    }
}

fn as_hwnd(value: isize) -> HWND {
    HWND(value as *mut std::ffi::c_void)
}

fn register_class() {
    let instance = match unsafe { GetModuleHandleW(None) } {
        Ok(instance) => instance,
        Err(_) => return,
    };
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(preview_proc),
        hInstance: instance.into(),
        hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
        lpszClassName: w!("RustLabsPreview"),
        ..Default::default()
    };
    let chrome = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(chrome_proc),
        hInstance: instance.into(),
        lpszClassName: w!("RustLabsChrome"),
        ..Default::default()
    };
    // A second launch in the same process gets ERROR_CLASS_ALREADY_EXISTS. That is fine.
    unsafe {
        let _ = RegisterClassW(&class);
        let _ = RegisterClassW(&chrome);
    }
}

unsafe extern "system" fn preview_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, message, wparam, lparam)
}

unsafe extern "system" fn chrome_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_TIMER {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            paint_chrome(hwnd);
        }
        return LRESULT(0);
    }
    if message == WM_SETCURSOR {
        aim_cursor(hwnd, cursor_point(hwnd));
        return LRESULT(1);
    }
    if message == WM_LBUTTONDOWN || message == WM_LBUTTONUP || message == WM_MOUSEMOVE {
        let packed = lparam.0 as u32;
        let point = POINT {
            x: (packed & 0xffff) as i16 as i32,
            y: (packed >> 16) as i16 as i32,
        };
        if message == WM_MOUSEMOVE && (wparam.0 & 0x0001) == 0 {
            aim_cursor(hwnd, point);
            return LRESULT(0);
        }
        if message == WM_LBUTTONDOWN {
            let _ = SetCapture(hwnd);
        }
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        let width = (rect.right - rect.left).max(1) as f32;
        let height = (rect.bottom - rect.top).max(1) as f32;
        let x = point.x as f32 / width;
        let y = point.y as f32 / height;
        let phase = if message == WM_LBUTTONDOWN {
            0
        } else if message == WM_LBUTTONUP {
            2
        } else {
            1
        };
        if let Ok(hook) = POINTER.lock() {
            if let Some(handler) = hook.as_ref() {
                handler(x, y, phase, width, height);
            }
        }
        if message == WM_LBUTTONUP {
            let _ = ReleaseCapture();
        }
        aim_cursor(hwnd, point);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

fn cursor_point(hwnd: HWND) -> POINT {
    let mut point = POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point);
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point);
    }
    point
}

fn aim_cursor(hwnd: HWND, point: POINT) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width = (rect.right - rect.left).max(1) as f32;
    let height = (rect.bottom - rect.top).max(1) as f32;
    let frame = current_frame();
    let cursor = if frame.shown && frame.width > 0.0 && frame.height > 0.0 {
        let left = frame.x * width;
        let top = frame.y * height;
        let box_w = frame.width * width;
        let box_h = frame.height * height;
        let handle = hit_handle_px(point.x as f32, point.y as f32, left, top, box_w, box_h);
        let inside = point.x as f32 >= left
            && point.y as f32 >= top
            && point.x as f32 <= left + box_w
            && point.y as f32 <= top + box_h;
        match handle {
            Some(0 | 4) => IDC_SIZENWSE,
            Some(2 | 6) => IDC_SIZENESW,
            Some(1 | 5) => IDC_SIZENS,
            Some(3 | 7) => IDC_SIZEWE,
            _ if inside => IDC_SIZEALL,
            _ => IDC_ARROW,
        }
    } else {
        IDC_ARROW
    };
    unsafe {
        if let Ok(loaded) = LoadCursorW(None, cursor) {
            SetCursor(Some(loaded));
        }
    }
}

fn hit_handle_px(x: f32, y: f32, left: f32, top: f32, width: f32, height: f32) -> Option<u8> {
    let points = [
        (left, top),
        (left + width * 0.5, top),
        (left + width, top),
        (left + width, top + height * 0.5),
        (left + width, top + height),
        (left + width * 0.5, top + height),
        (left, top + height),
        (left, top + height * 0.5),
    ];
    points
        .iter()
        .position(|(px, py)| (x - px).abs() <= 10.0 && (y - py).abs() <= 10.0)
        .map(|index| index as u8)
}

fn current_frame() -> PreviewFrame {
    let arc = FRAME.lock().ok().and_then(|slot| slot.clone());
    let Some(arc) = arc else {
        return PreviewFrame::hidden();
    };
    let frame = arc.lock().unwrap_or_else(|err| err.into_inner()).clone();
    frame
}

fn paint_chrome(hwnd: HWND) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width < 2 || height < 2 {
        return;
    }
    let frame = current_frame();
    if let Ok(painted) = PAINTED.lock() {
        if *painted == (frame.token, width, height) {
            return;
        }
    }
    if paint_layered(hwnd, width, height, &frame) {
        if let Ok(mut painted) = PAINTED.lock() {
            *painted = (frame.token, width, height);
        }
    }
}

fn paint_layered(hwnd: HWND, width: i32, height: i32, frame: &PreviewFrame) -> bool {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [Default::default()],
    };
    let mut bits = std::ptr::null_mut();
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return false;
        }
        let memory = CreateCompatibleDC(Some(screen));
        if memory.is_invalid() {
            ReleaseDC(None, screen);
            return false;
        }
        let bitmap =
            match CreateDIBSection(Some(memory), &mut info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) => bitmap,
                Err(err) => {
                    log_paint(err.to_string());
                    let _ = DeleteDC(memory);
                    ReleaseDC(None, screen);
                    return false;
                }
            };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            return false;
        }
        let pixels = width as usize * height as usize * 4;
        std::ptr::write_bytes(bits, 0, pixels);
        if frame.shown && frame.width > 0.0 && frame.height > 0.0 {
            let buffer = std::slice::from_raw_parts_mut(bits as *mut u8, pixels);
            draw_frame(buffer, width, height, frame);
        }
        let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
        let mut window = RECT::default();
        let _ = GetWindowRect(hwnd, &mut window);
        let origin = POINT {
            x: window.left,
            y: window.top,
        };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let updated = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&origin),
            Some(&size),
            Some(memory),
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        if let Err(err) = &updated {
            log_paint(err.to_string());
        }
        if !previous.is_invalid() {
            SelectObject(memory, previous);
        }
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        updated.is_ok()
    }
}

fn log_paint(message: String) {
    if ULW_LOGGED
        .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        tracing::warn!(%message, "selection frame did not paint");
    }
}

fn draw_frame(buffer: &mut [u8], width: i32, height: i32, frame: &PreviewFrame) {
    let left = (frame.x * width as f32).round() as i32;
    let top = (frame.y * height as f32).round() as i32;
    let right = ((frame.x + frame.width) * width as f32).round() as i32;
    let bottom = ((frame.y + frame.height) * height as f32).round() as i32;
    let mint = [132, 220, 61, 255];
    // Alpha 0 would let the click fall through the frame. One counts as a hit and stays invisible.
    fill(
        buffer,
        width,
        height,
        left,
        top,
        right,
        bottom,
        [0, 0, 0, 1],
    );
    stroke(buffer, width, height, left, top, right, bottom, 2, mint);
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
    for (x, y) in points {
        let handle = clamp_handle(x, y, width, height, 5);
        fill(
            buffer,
            width,
            height,
            handle.0,
            handle.1,
            handle.2,
            handle.3,
            [48, 36, 16, 255],
        );
        fill(
            buffer,
            width,
            height,
            handle.0 + 1,
            handle.1 + 1,
            handle.2 - 1,
            handle.3 - 1,
            [255, 255, 255, 255],
        );
    }
}

fn clamp_handle(x: i32, y: i32, width: i32, height: i32, half: i32) -> (i32, i32, i32, i32) {
    let size = half * 2;
    let left = (x - half).clamp(0, (width - size).max(0));
    let top = (y - half).clamp(0, (height - size).max(0));
    (left, top, left + size, top + size)
}

fn stroke(
    buffer: &mut [u8],
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    thickness: i32,
    color: [u8; 4],
) {
    fill(
        buffer,
        width,
        height,
        left,
        top,
        right,
        top + thickness,
        color,
    );
    fill(
        buffer,
        width,
        height,
        left,
        bottom - thickness,
        right,
        bottom,
        color,
    );
    fill(
        buffer,
        width,
        height,
        left,
        top,
        left + thickness,
        bottom,
        color,
    );
    fill(
        buffer,
        width,
        height,
        right - thickness,
        top,
        right,
        bottom,
        color,
    );
}

fn fill(
    buffer: &mut [u8],
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    color: [u8; 4],
) {
    let left = left.clamp(0, width);
    let right = right.clamp(left, width);
    let top = top.clamp(0, height);
    let bottom = bottom.clamp(top, height);
    for y in top..bottom {
        let row = height - 1 - y;
        for x in left..right {
            let index = ((row * width + x) * 4) as usize;
            buffer[index..index + 4].copy_from_slice(&color);
        }
    }
}
