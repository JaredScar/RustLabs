//! Frame delay for sources that draw themselves.
//!
//! OBS's "Video Delay (Async)" only queues frames a source submits through the
//! async video path. Display capture, window capture, and images never do that,
//! so the stock filter leaves them unchanged. This filter renders the source and
//! shows an earlier copy.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use libobs_wrapper::runtime::ObsRuntime;
use libobs_wrapper::sys as libobs;

pub(crate) const ID: &str = "rustlabs_video_delay";
pub(crate) const DEFAULT_DELAY_MS: i64 = 200;
const MAX_DELAY_MS: i64 = 500;
const MAX_FRAMES: usize = 32;

struct Slot {
    texture: *mut libobs::gs_texture_t,
    width: u32,
    height: u32,
}

struct DelayFilter {
    source: *mut libobs::obs_source_t,
    delay_ms: AtomicI64,
    busy: bool,
    scratch: *mut libobs::gs_texrender_t,
    slots: Vec<Slot>,
    cursor: usize,
    filled: usize,
}

pub(crate) fn ensure_registered(
    runtime: &ObsRuntime,
) -> Result<(), libobs_wrapper::utils::ObsError> {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.load(Ordering::Acquire) {
        return Ok(());
    }
    runtime.run_with_obs_result(|| unsafe { register() })?;
    REGISTERED.store(true, Ordering::Release);
    Ok(())
}

unsafe fn register() {
    let mut info: libobs::obs_source_info = std::mem::zeroed();
    info.id = c"rustlabs_video_delay".as_ptr();
    info.type_ = libobs::obs_source_type_OBS_SOURCE_TYPE_FILTER;
    info.output_flags = libobs::OBS_SOURCE_VIDEO;
    info.get_name = Some(get_name);
    info.create = Some(create);
    info.destroy = Some(destroy);
    info.get_width = Some(get_width);
    info.get_height = Some(get_height);
    info.get_defaults = Some(get_defaults);
    info.get_properties = Some(get_properties);
    info.update = Some(update);
    info.video_render = Some(video_render);
    libobs::obs_register_source_s(&info, std::mem::size_of::<libobs::obs_source_info>());
}

unsafe extern "C" fn get_name(_type_data: *mut c_void) -> *const std::os::raw::c_char {
    c"Video Delay".as_ptr()
}

unsafe extern "C" fn create(
    settings: *mut libobs::obs_data_t,
    source: *mut libobs::obs_source_t,
) -> *mut c_void {
    let filter = Box::new(DelayFilter {
        source,
        delay_ms: AtomicI64::new(DEFAULT_DELAY_MS),
        busy: false,
        scratch: std::ptr::null_mut(),
        slots: Vec::new(),
        cursor: 0,
        filled: 0,
    });
    let data = Box::into_raw(filter) as *mut c_void;
    update(data, settings);
    data
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let filter = Box::from_raw(data as *mut DelayFilter);
    libobs::obs_enter_graphics();
    release_graphics(&filter);
    libobs::obs_leave_graphics();
}

unsafe extern "C" fn get_width(data: *mut c_void) -> u32 {
    target_size(data).0
}

unsafe extern "C" fn get_height(data: *mut c_void) -> u32 {
    target_size(data).1
}

unsafe fn target_size(data: *mut c_void) -> (u32, u32) {
    if data.is_null() {
        return (0, 0);
    }
    let filter = &*(data as *const DelayFilter);
    let target = libobs::obs_filter_get_target(filter.source);
    if target.is_null() {
        return (0, 0);
    }
    (
        libobs::obs_source_get_base_width(target),
        libobs::obs_source_get_base_height(target),
    )
}

unsafe extern "C" fn get_defaults(settings: *mut libobs::obs_data_t) {
    if settings.is_null() {
        return;
    }
    libobs::obs_data_set_default_int(settings, c"delay_ms".as_ptr(), DEFAULT_DELAY_MS);
}

unsafe extern "C" fn get_properties(_data: *mut c_void) -> *mut libobs::obs_properties_t {
    let props = libobs::obs_properties_create();
    let delay = libobs::obs_properties_add_int_slider(
        props,
        c"delay_ms".as_ptr(),
        c"Delay".as_ptr(),
        0,
        MAX_DELAY_MS as i32,
        10,
    );
    libobs::obs_property_int_set_suffix(delay, c" ms".as_ptr());
    props
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut libobs::obs_data_t) {
    if data.is_null() {
        return;
    }
    let filter = &*(data as *const DelayFilter);
    let delay = if settings.is_null() {
        DEFAULT_DELAY_MS
    } else {
        libobs::obs_data_get_int(settings, c"delay_ms".as_ptr())
    };
    filter
        .delay_ms
        .store(delay.clamp(0, MAX_DELAY_MS), Ordering::Relaxed);
}

unsafe extern "C" fn video_render(data: *mut c_void, _effect: *mut libobs::gs_effect_t) {
    if data.is_null() {
        return;
    }
    let filter = &mut *(data as *mut DelayFilter);
    if filter.busy {
        libobs::obs_source_skip_video_filter(filter.source);
        return;
    }
    let target = libobs::obs_filter_get_target(filter.source);
    let width = libobs::obs_source_get_base_width(target);
    let height = libobs::obs_source_get_base_height(target);
    let frames = buffered_frames(filter.delay_ms.load(Ordering::Relaxed), video_fps());
    if target.is_null() || width == 0 || height == 0 || frames == 0 {
        release_slots(filter);
        libobs::obs_source_skip_video_filter(filter.source);
        return;
    }

    filter.busy = true;
    let captured = capture(filter, target, width, height);
    filter.busy = false;
    if captured.is_null() || !ensure_slots(filter, frames, width, height) {
        libobs::obs_source_skip_video_filter(filter.source);
        return;
    }

    let capacity = filter.slots.len();
    let index = filter.cursor % capacity;
    libobs::gs_copy_texture(filter.slots[index].texture, captured);
    filter.cursor = (index + 1) % capacity;
    if filter.filled < capacity {
        filter.filled += 1;
    }
    let draw = oldest_slot(filter.cursor, filter.filled, capacity);
    draw_texture(filter.slots[draw].texture, width, height);
}

unsafe fn capture(
    filter: &mut DelayFilter,
    target: *mut libobs::obs_source_t,
    width: u32,
    height: u32,
) -> *mut libobs::gs_texture_t {
    if filter.scratch.is_null() {
        filter.scratch = libobs::gs_texrender_create(
            libobs::gs_color_format_GS_RGBA,
            libobs::gs_zstencil_format_GS_ZS_NONE,
        );
    }
    if filter.scratch.is_null() {
        return std::ptr::null_mut();
    }
    libobs::gs_texrender_reset(filter.scratch);
    if !libobs::gs_texrender_begin(filter.scratch, width, height) {
        return std::ptr::null_mut();
    }
    let clear = libobs::vec4 {
        __bindgen_anon_1: libobs::vec4__bindgen_ty_1 {
            __bindgen_anon_1: libobs::vec4__bindgen_ty_1__bindgen_ty_1 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 0.0,
            },
        },
    };
    libobs::gs_clear(libobs::GS_CLEAR_COLOR, &clear, 0.0, 0);
    libobs::gs_ortho(0.0, width as f32, 0.0, height as f32, -100.0, 100.0);
    libobs::gs_set_viewport(0, 0, width as i32, height as i32);
    libobs::obs_source_video_render(target);
    libobs::gs_texrender_end(filter.scratch);
    libobs::gs_texrender_get_texture(filter.scratch)
}

unsafe fn ensure_slots(filter: &mut DelayFilter, count: usize, width: u32, height: u32) -> bool {
    let size_changed = filter
        .slots
        .first()
        .is_some_and(|slot| slot.width != width || slot.height != height);
    if filter.slots.len() == count && !size_changed {
        return true;
    }
    release_slots(filter);
    filter.slots.reserve(count);
    for _ in 0..count {
        let texture = libobs::gs_texture_create(
            width,
            height,
            libobs::gs_color_format_GS_RGBA,
            1,
            std::ptr::null_mut(),
            0,
        );
        if texture.is_null() {
            release_slots(filter);
            return false;
        }
        filter.slots.push(Slot {
            texture,
            width,
            height,
        });
    }
    true
}

unsafe fn release_slots(filter: &mut DelayFilter) {
    for slot in filter.slots.drain(..) {
        libobs::gs_texture_destroy(slot.texture);
    }
    filter.cursor = 0;
    filter.filled = 0;
}

unsafe fn release_graphics(filter: &DelayFilter) {
    for slot in &filter.slots {
        libobs::gs_texture_destroy(slot.texture);
    }
    if !filter.scratch.is_null() {
        libobs::gs_texrender_destroy(filter.scratch);
    }
}

unsafe fn draw_texture(texture: *mut libobs::gs_texture_t, width: u32, height: u32) {
    if texture.is_null() {
        return;
    }
    let effect = libobs::obs_get_base_effect(libobs::obs_base_effect_OBS_EFFECT_DEFAULT);
    if effect.is_null() {
        return;
    }
    let image = libobs::gs_effect_get_param_by_name(effect, c"image".as_ptr());
    if image.is_null() {
        return;
    }
    libobs::gs_effect_set_texture(image, texture);
    libobs::gs_blend_state_push();
    libobs::gs_blend_function(
        libobs::gs_blend_type_GS_BLEND_ONE,
        libobs::gs_blend_type_GS_BLEND_INVSRCALPHA,
    );
    while libobs::gs_effect_loop(effect, c"Draw".as_ptr()) {
        libobs::gs_draw_sprite(texture, 0, width, height);
    }
    libobs::gs_blend_state_pop();
}

unsafe fn video_fps() -> u32 {
    let mut info: libobs::obs_video_info = std::mem::zeroed();
    if !libobs::obs_get_video_info(&mut info) || info.fps_den == 0 {
        return 60;
    }
    (info.fps_num / info.fps_den).clamp(1, 240)
}

pub(crate) fn buffered_frames(delay_ms: i64, fps: u32) -> usize {
    let delay_ms = delay_ms.clamp(0, MAX_DELAY_MS);
    if delay_ms == 0 || fps == 0 {
        return 0;
    }
    let frames = (delay_ms as u64 * u64::from(fps)).div_ceil(1000);
    frames.clamp(1, MAX_FRAMES as u64) as usize
}

pub(crate) fn oldest_slot(cursor: usize, filled: usize, capacity: usize) -> usize {
    if capacity == 0 || filled == 0 {
        return 0;
    }
    let filled = filled.min(capacity);
    (cursor + capacity - filled) % capacity
}

#[cfg(test)]
mod tests {
    use super::{buffered_frames, oldest_slot};

    #[test]
    fn zero_delay_keeps_no_frames() {
        assert_eq!(buffered_frames(0, 60), 0);
    }

    #[test]
    fn delay_is_capped_to_the_frame_ring() {
        assert_eq!(buffered_frames(200, 60), 12);
        assert_eq!(buffered_frames(500, 60), 30);
        assert_eq!(buffered_frames(20_000, 60), 30);
    }

    #[test]
    fn oldest_slot_follows_the_ring() {
        assert_eq!(oldest_slot(1, 1, 3), 0);
        assert_eq!(oldest_slot(0, 3, 3), 0);
        assert_eq!(oldest_slot(1, 3, 3), 1);
    }
}
