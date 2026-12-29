//! Panic-safe C ABI bridge between the safe Rust LumaView engine and the native
//! KDE Frameworks 6 / Qt 6.12 C++20 shell.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unimplemented,
        clippy::todo,
        clippy::unreachable
    )
)]

use lumaview_catalog::{CatalogErrorCode, WakeupCallback};
use lumaview_cms::{DisplayColorSpace, probe_wayland_color_management};
use lumaview_session::{FilmstripMetrics, LumaViewSession, RectF, TileGridMetrics, ViewMode};
use std::ffi::{CStr, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct LumaViewRectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl From<RectF> for LumaViewRectF {
    fn from(r: RectF) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct LumaViewWaylandDiagnostics {
    pub is_wayland: bool,
    pub protocol_supported: bool,
    pub parametric_supported: bool,
    pub icc_v2_v4_supported: bool,
    pub supports_display_p3: bool,
    pub supports_adobe_rgb: bool,
    pub supports_bt2020: bool,
    pub output_count: u32,
    pub any_wide_gamut_output: bool,
    pub has_icc_output_profile: bool,
    pub detected_gamut: u8,
    pub recommended_space: u8,
    pub recommended_space_8bit: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LumaViewActiveImageView {
    pub valid: bool,
    pub rgba16_pixels: *const u16,
    pub width: u32,
    pub height: u32,
    pub texture_generation: u64,
    pub has_alpha: bool,
    pub bit_depth: u8,
    pub exif_orientation: u8,
    pub file_size: u64,
    pub display_space: u8,
    pub draw_rect: LumaViewRectF,
    pub effective_zoom: f32,
    pub is_fit: bool,
}

impl Default for LumaViewActiveImageView {
    fn default() -> Self {
        Self {
            valid: false,
            rgba16_pixels: std::ptr::null(),
            width: 0,
            height: 0,
            texture_generation: 0,
            has_alpha: false,
            bit_depth: 0,
            exif_orientation: 1,
            file_size: 0,
            display_space: 0,
            draw_rect: LumaViewRectF::default(),
            effective_zoom: 1.0,
            is_fit: true,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LumaViewThumbnailView {
    pub valid: bool,
    pub rgba8_pixels: *const u8,
    pub width: u32,
    pub height: u32,
    pub generation: u64,
}

impl Default for LumaViewThumbnailView {
    fn default() -> Self {
        Self {
            valid: false,
            rgba8_pixels: std::ptr::null(),
            width: 0,
            height: 0,
            generation: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct LumaViewFilmstripMetrics {
    pub strip_rect: LumaViewRectF,
    pub content_w_px: f32,
    pub scroll_px: f32,
    pub max_scroll_px: f32,
    pub track_rect: LumaViewRectF,
    pub thumb_rect: LumaViewRectF,
}

impl From<FilmstripMetrics> for LumaViewFilmstripMetrics {
    fn from(m: FilmstripMetrics) -> Self {
        Self {
            strip_rect: m.strip_rect.into(),
            content_w_px: m.content_w_px,
            scroll_px: m.scroll_px,
            max_scroll_px: m.max_scroll_px,
            track_rect: m.track_rect.into(),
            thumb_rect: m.thumb_rect.into(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct LumaViewTileGridMetrics {
    pub columns: usize,
    pub rows: usize,
    pub tile_w_px: f32,
    pub tile_h_px: f32,
    pub cell_h_px: f32,
    pub gap_px: f32,
    pub margin_px: f32,
    pub label_h_px: f32,
    pub content_h_px: f32,
    pub scroll_px: f32,
    pub max_scroll_px: f32,
}

impl From<TileGridMetrics> for LumaViewTileGridMetrics {
    fn from(m: TileGridMetrics) -> Self {
        Self {
            columns: m.columns,
            rows: m.rows,
            tile_w_px: m.tile_w_px,
            tile_h_px: m.tile_h_px,
            cell_h_px: m.cell_h_px,
            gap_px: m.gap_px,
            margin_px: m.margin_px,
            label_h_px: m.label_h_px,
            content_h_px: m.content_h_px,
            scroll_px: m.scroll_px,
            max_scroll_px: m.max_scroll_px,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct LumaViewStatus {
    pub has_active_image: bool,
    pub is_loading: bool,
    pub directory_scanned: bool,
    pub current_index: usize,
    pub total_entries: usize,
    pub view_mode: u8,
    pub display_space: u8,
    pub effective_zoom: f32,
    pub is_fit: bool,
    pub error_code: u8,
}

pub struct LumaViewHandle {
    session: LumaViewSession,
    wakeup_fd: c_int,
}

impl Drop for LumaViewHandle {
    fn drop(&mut self) {
        self.session.set_wakeup_callback(None);
        if self.wakeup_fd >= 0 {
            unsafe {
                libc::close(self.wakeup_fd);
            }
        }
    }
}

fn write_utf8_to_buf(s: &str, buf: *mut c_char, buf_len: usize) -> usize {
    let bytes = s.as_bytes();
    if buf.is_null() || buf_len == 0 {
        return bytes.len();
    }
    let mut n = bytes.len().min(buf_len - 1);
    // Avoid splitting a multi-byte UTF-8 sequence.
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), buf, n);
        *buf.add(n) = 0;
    }
    bytes.len()
}

fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}

fn with_handle<T: Default>(
    handle: *const LumaViewHandle,
    f: impl FnOnce(&LumaViewHandle) -> T,
) -> T {
    if handle.is_null() {
        return T::default();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        f(h)
    }))
    .unwrap_or_default()
}

fn with_handle_mut<T: Default>(
    handle: *mut LumaViewHandle,
    f: impl FnOnce(&mut LumaViewHandle) -> T,
) -> T {
    if handle.is_null() {
        return T::default();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &mut *handle };
        f(h)
    }))
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_probe_wayland() -> LumaViewWaylandDiagnostics {
    catch_unwind(|| {
        let d = probe_wayland_color_management();
        LumaViewWaylandDiagnostics {
            is_wayland: d.is_wayland,
            protocol_supported: d.protocol_supported,
            parametric_supported: d.parametric_supported,
            icc_v2_v4_supported: d.icc_v2_v4_supported,
            supports_display_p3: d.supports_display_p3,
            supports_adobe_rgb: d.supports_adobe_rgb,
            supports_bt2020: d.supports_bt2020,
            output_count: d.output_count,
            any_wide_gamut_output: d.any_wide_gamut_output,
            has_icc_output_profile: d.has_icc_output_profile,
            detected_gamut: d.detected_gamut as u8,
            recommended_space: d.recommended_space as u8,
            recommended_space_8bit: d.recommended_space_8bit as u8,
        }
    })
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_create(display_space: u8) -> *mut LumaViewHandle {
    catch_unwind(|| {
        #[cfg(target_os = "linux")]
        let wakeup_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        #[cfg(not(target_os = "linux"))]
        let wakeup_fd: c_int = -1;

        let wakeup: Option<WakeupCallback> = if wakeup_fd >= 0 {
            let fd = wakeup_fd;
            Some(Arc::new(move || {
                let val: u64 = 1;
                unsafe {
                    let _ = libc::write(fd, (&raw const val).cast(), std::mem::size_of::<u64>());
                }
            }))
        } else {
            None
        };

        let session = LumaViewSession::new(DisplayColorSpace::from_u8(display_space), wakeup);
        Box::into_raw(Box::new(LumaViewHandle { session, wakeup_fd }))
    })
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_destroy(handle: *mut LumaViewHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(handle));
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_wakeup_fd(handle: *const LumaViewHandle) -> c_int {
    if handle.is_null() {
        return -1;
    }
    catch_unwind(AssertUnwindSafe(|| unsafe { (*handle).wakeup_fd })).unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_poll_events(handle: *mut LumaViewHandle) -> bool {
    with_handle_mut(handle, |h| {
        if h.wakeup_fd >= 0 {
            let mut val: u64 = 0;
            unsafe {
                let _ = libc::read(
                    h.wakeup_fd,
                    (&raw mut val).cast(),
                    std::mem::size_of::<u64>(),
                );
            }
        }
        h.session.poll_events()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_display_space(handle: *mut LumaViewHandle, display_space: u8) {
    with_handle_mut(handle, |h| {
        h.session
            .set_display_space(DisplayColorSpace::from_u8(display_space));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_viewport(
    handle: *mut LumaViewHandle,
    width_px: f32,
    height_px: f32,
    dpr: f32,
) {
    with_handle_mut(handle, |h| {
        h.session.set_viewport(width_px, height_px, dpr);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_view_mode(handle: *mut LumaViewHandle, view_mode: u8) {
    with_handle_mut(handle, |h| {
        h.session.set_view_mode(ViewMode::from_u8(view_mode));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_view_mode(handle: *const LumaViewHandle) -> u8 {
    with_handle(handle, |h| h.session.view_mode() as u8)
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_upscale_small_images(handle: *mut LumaViewHandle, upscale: bool) {
    with_handle_mut(handle, |h| {
        h.session.set_upscale_small_images(upscale);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_tile_size_logical(handle: *mut LumaViewHandle, size_logical: f32) {
    with_handle_mut(handle, |h| {
        h.session.set_tile_size_logical(size_logical);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_tile_size_logical(handle: *const LumaViewHandle) -> f32 {
    with_handle(handle, |h| h.session.tile_size_logical())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_clear_disk_thumbnail_cache(handle: *const LumaViewHandle) {
    with_handle(handle, |h| {
        h.session.clear_disk_thumbnail_cache();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_open_file(
    handle: *mut LumaViewHandle,
    path_utf8: *const c_char,
) -> bool {
    let Some(path_str) = cstr_to_str(path_utf8) else {
        return false;
    };
    with_handle_mut(handle, |h| {
        h.session.open_file(Path::new(path_str));
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_open_directory(
    handle: *mut LumaViewHandle,
    dir_utf8: *const c_char,
) -> i32 {
    let Some(dir_str) = cstr_to_str(dir_utf8) else {
        return -1;
    };
    with_handle_mut(handle, |h| {
        match h.session.open_directory(Path::new(dir_str)) {
            Ok(count) => i32::try_from(count).unwrap_or(i32::MAX),
            Err(_) => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_select_index(handle: *mut LumaViewHandle, index: usize) -> bool {
    with_handle_mut(handle, |h| h.session.select_index(index))
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_next_image(handle: *mut LumaViewHandle) -> bool {
    with_handle_mut(handle, |h| h.session.next_image())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_prev_image(handle: *mut LumaViewHandle) -> bool {
    with_handle_mut(handle, |h| h.session.prev_image())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_first_image(handle: *mut LumaViewHandle) -> bool {
    with_handle_mut(handle, |h| h.session.first_image())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_last_image(handle: *mut LumaViewHandle) -> bool {
    with_handle_mut(handle, |h| h.session.last_image())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_navigate_grid_2d(
    handle: *mut LumaViewHandle,
    dx: isize,
    dy: isize,
) -> bool {
    with_handle_mut(handle, |h| h.session.navigate_grid_2d(dx, dy))
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_zoom_at_cursor(
    handle: *mut LumaViewHandle,
    wheel_steps: f32,
    cx_px: f32,
    cy_px: f32,
) {
    with_handle_mut(handle, |h| {
        h.session.zoom_at_cursor(wheel_steps, cx_px, cy_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_zoom_step_center(handle: *mut LumaViewHandle, zoom_in: bool) {
    with_handle_mut(handle, |h| {
        h.session.zoom_step_center(zoom_in);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_zoom_fit(handle: *mut LumaViewHandle) {
    with_handle_mut(handle, |h| {
        h.session.set_zoom_fit();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_zoom_100(handle: *mut LumaViewHandle) {
    with_handle_mut(handle, |h| {
        h.session.set_zoom_100();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_pan_by(handle: *mut LumaViewHandle, dx_px: f32, dy_px: f32) {
    with_handle_mut(handle, |h| {
        h.session.pan_by(dx_px, dy_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_filmstrip_rect(
    handle: *const LumaViewHandle,
    out_rect: *mut LumaViewRectF,
) -> bool {
    if out_rect.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(r) = h.session.filmstrip_rect() else {
            return false;
        };
        unsafe {
            *out_rect = r.into();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_filmstrip_item_rect(
    handle: *const LumaViewHandle,
    index: usize,
    out_rect: *mut LumaViewRectF,
) -> bool {
    if out_rect.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(r) = h.session.filmstrip_item_rect(index) else {
            return false;
        };
        unsafe {
            *out_rect = r.into();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_filmstrip_hit_test(
    handle: *const LumaViewHandle,
    px: f32,
    py: f32,
    out_index: *mut usize,
) -> bool {
    if out_index.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(idx) = h.session.filmstrip_hit_test(px, py) else {
            return false;
        };
        unsafe {
            *out_index = idx;
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_visible_filmstrip_range(
    handle: *const LumaViewHandle,
    out_first: *mut usize,
    out_last: *mut usize,
) -> bool {
    if out_first.is_null() || out_last.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some((lo, hi)) = h.session.visible_filmstrip_range() else {
            return false;
        };
        unsafe {
            *out_first = lo;
            *out_last = hi;
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_filmstrip_metrics(
    handle: *const LumaViewHandle,
    out_metrics: *mut LumaViewFilmstripMetrics,
) -> bool {
    if out_metrics.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(m) = h.session.filmstrip_metrics() else {
            return false;
        };
        unsafe {
            *out_metrics = m.into();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_filmstrip_scroll(handle: *mut LumaViewHandle, scroll_px: f32) {
    with_handle_mut(handle, |h| {
        h.session.set_filmstrip_scroll(scroll_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_scroll_filmstrip(handle: *mut LumaViewHandle, delta_px: f32) {
    with_handle_mut(handle, |h| {
        h.session.scroll_filmstrip(delta_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_tile_grid_metrics(
    handle: *const LumaViewHandle,
) -> LumaViewTileGridMetrics {
    with_handle(handle, |h| h.session.tile_grid_metrics().into())
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_tile_rect(
    handle: *const LumaViewHandle,
    index: usize,
    out_rect: *mut LumaViewRectF,
) -> bool {
    if out_rect.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(r) = h.session.tile_rect(index) else {
            return false;
        };
        unsafe {
            *out_rect = r.into();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_tile_cell_rect(
    handle: *const LumaViewHandle,
    index: usize,
    out_rect: *mut LumaViewRectF,
) -> bool {
    if out_rect.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(r) = h.session.tile_cell_rect(index) else {
            return false;
        };
        unsafe {
            *out_rect = r.into();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_tile_hit_test(
    handle: *const LumaViewHandle,
    px: f32,
    py: f32,
    out_index: *mut usize,
) -> bool {
    if out_index.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some(idx) = h.session.tile_hit_test(px, py) else {
            return false;
        };
        unsafe {
            *out_index = idx;
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_visible_tile_range(
    handle: *const LumaViewHandle,
    out_first: *mut usize,
    out_last: *mut usize,
) -> bool {
    if out_first.is_null() || out_last.is_null() {
        return false;
    }
    with_handle(handle, |h| {
        let Some((lo, hi)) = h.session.visible_tile_range() else {
            return false;
        };
        unsafe {
            *out_first = lo;
            *out_last = hi;
        }
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_set_grid_scroll(handle: *mut LumaViewHandle, scroll_px: f32) {
    with_handle_mut(handle, |h| {
        h.session.set_grid_scroll(scroll_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_scroll_grid(handle: *mut LumaViewHandle, delta_px: f32) {
    with_handle_mut(handle, |h| {
        h.session.scroll_grid(delta_px);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_status(handle: *const LumaViewHandle) -> LumaViewStatus {
    with_handle(handle, |h| {
        let cat = h.session.catalog();
        LumaViewStatus {
            has_active_image: cat.active_image().is_some(),
            is_loading: cat.is_loading(),
            directory_scanned: cat.is_directory_scanned(),
            current_index: cat.current_index().unwrap_or(0),
            total_entries: cat.len(),
            view_mode: h.session.view_mode() as u8,
            display_space: h.session.display_space() as u8,
            effective_zoom: h.session.effective_zoom(),
            is_fit: h.session.is_fit_to_window(),
            error_code: cat
                .last_error()
                .map_or(CatalogErrorCode::None as u8, |(c, _)| c as u8),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_image(
    handle: *const LumaViewHandle,
) -> LumaViewActiveImageView {
    with_handle(handle, |h| {
        let Some(active) = h.session.active_image() else {
            return LumaViewActiveImageView::default();
        };
        let draw_rect = h
            .session
            .image_draw_rect()
            .unwrap_or(RectF::new(0.0, 0.0, 1.0, 1.0));
        LumaViewActiveImageView {
            valid: true,
            rgba16_pixels: active.display_rgba16.data.as_ptr(),
            width: active.display_rgba16.width,
            height: active.display_rgba16.height,
            texture_generation: active.texture_generation,
            has_alpha: active.source.has_alpha,
            bit_depth: active.source.bit_depth_per_channel,
            exif_orientation: active.source.exif_orientation,
            file_size: active.file_size,
            display_space: active.display_space as u8,
            draw_rect: draw_rect.into(),
            effective_zoom: h.session.effective_zoom(),
            is_fit: h.session.is_fit_to_window(),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_thumbnail(
    handle: *const LumaViewHandle,
    index: usize,
) -> LumaViewThumbnailView {
    with_handle(handle, |h| {
        let Some(thumb) = h.session.get_thumbnail(index) else {
            return LumaViewThumbnailView::default();
        };
        LumaViewThumbnailView {
            valid: true,
            rgba8_pixels: thumb.rgba8.as_ptr(),
            width: thumb.width,
            height: thumb.height,
            generation: thumb.generation,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_request_visible_thumbnails(
    handle: *mut LumaViewHandle,
    first_idx: usize,
    last_idx: usize,
) {
    with_handle_mut(handle, |h| {
        h.session.request_visible_thumbnails(first_idx, last_idx);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_path(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session.active_image().map_or(0, |a| {
            write_utf8_to_buf(&a.path.to_string_lossy(), buf, buf_len)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_filename(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session
            .active_image()
            .map_or(0, |a| write_utf8_to_buf(&a.file_name, buf, buf_len))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_format(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session.active_image().map_or(0, |a| {
            write_utf8_to_buf(a.source.format.name(), buf, buf_len)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_profile_name(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session.active_image().map_or(0, |a| {
            write_utf8_to_buf(&a.source.profile_name, buf, buf_len)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_camera_model(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session
            .active_image()
            .and_then(|a| a.source.camera_model.as_deref())
            .map_or(0, |s| write_utf8_to_buf(s, buf, buf_len))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_active_exposure_info(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session
            .active_image()
            .and_then(|a| a.source.exposure_info.as_deref())
            .map_or(0, |s| write_utf8_to_buf(s, buf, buf_len))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_entry_filename(
    handle: *const LumaViewHandle,
    index: usize,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session
            .entries()
            .get(index)
            .map_or(0, |e| write_utf8_to_buf(&e.file_name, buf, buf_len))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_entry_path(
    handle: *const LumaViewHandle,
    index: usize,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session.entries().get(index).map_or(0, |e| {
            write_utf8_to_buf(&e.path.to_string_lossy(), buf, buf_len)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn lumaview_get_last_error_detail(
    handle: *const LumaViewHandle,
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    with_handle(handle, |h| {
        h.session
            .catalog()
            .last_error()
            .map_or(0, |(_, s)| write_utf8_to_buf(s, buf, buf_len))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn ffi_handles_null_pointers_and_lifecycle_safely() {
        assert!(!lumaview_poll_events(std::ptr::null_mut()));
        assert!(!lumaview_open_file(std::ptr::null_mut(), std::ptr::null()));
        lumaview_destroy(std::ptr::null_mut());

        let h = lumaview_create(0);
        assert!(!h.is_null());
        let st = lumaview_get_status(h);
        assert!(!st.has_active_image);
        assert!(!st.directory_scanned);

        let fake = CString::new("/tmp/does-not-exist.cr3").unwrap();
        assert!(lumaview_open_file(h, fake.as_ptr()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while lumaview_get_status(h).is_loading && std::time::Instant::now() < deadline {
            lumaview_poll_events(h);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            lumaview_get_status(h).error_code,
            CatalogErrorCode::RawRejected as u8
        );
        lumaview_destroy(h);
    }
}
