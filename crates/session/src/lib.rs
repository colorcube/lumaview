//! Headless LumaView session state: view modes (`Single`, `Filmstrip`, `TileGrid`),
//! cursor-invariant zoom/pan math, and virtualized filmstrip / tile-grid geometry.
#![forbid(unsafe_code)]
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

use lumaview_catalog::{
    ActiveImageState, CatalogController, CatalogEntry, CatalogErrorCode, ThumbnailData,
    WakeupCallback,
};
use lumaview_cms::DisplayColorSpace;
use std::path::Path;

pub const ZOOM_MIN: f32 = 0.05;
pub const ZOOM_MAX: f32 = 32.0;
pub const ZOOM_WHEEL_FACTOR: f32 = 1.15;
pub const ZOOM_STEP_FACTOR: f32 = 1.25;
pub const FILMSTRIP_HEIGHT_LOGICAL: f32 = 128.0;
pub const FILMSTRIP_PADDING_LOGICAL: f32 = 8.0;
pub const FILMSTRIP_SCROLLBAR_LOGICAL: f32 = 14.0;
pub const TILE_SIZE_MIN: f32 = 120.0;
pub const TILE_SIZE_MAX: f32 = 360.0;
pub const TILE_GAP_LOGICAL: f32 = 14.0;
pub const TILE_LABEL_HEIGHT_LOGICAL: f32 = 24.0;
pub const TILE_MARGIN_LOGICAL: f32 = 16.0;
pub const TILE_SCROLLBAR_LOGICAL: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ViewMode {
    #[default]
    Single = 0,
    Filmstrip = 1,
    TileGrid = 2,
}

impl ViewMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Filmstrip,
            2 => Self::TileGrid,
            _ => Self::Single,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoomMode {
    FitToWindow,
    Manual(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Complete geometry of the bottom filmstrip and its horizontal scrollbar (in physical device pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmstripMetrics {
    pub strip_rect: RectF,
    pub content_w_px: f32,
    pub scroll_px: f32,
    pub max_scroll_px: f32,
    pub track_rect: RectF,
    pub thumb_rect: RectF,
}

/// Complete geometry of the tile-grid view (in physical device pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileGridMetrics {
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

/// Central headless session combining catalog, view mode, zoom/pan, and scroll states.
pub struct LumaViewSession {
    catalog: CatalogController,
    view_mode: ViewMode,
    zoom_mode: ZoomMode,
    /// Image top-left offset in physical pixels relative to the image canvas area.
    pan_x_px: f32,
    pan_y_px: f32,
    viewport_w_px: f32,
    viewport_h_px: f32,
    device_pixel_ratio: f32,
    upscale_small_images: bool,
    filmstrip_scroll_px: f32,
    tile_scroll_px: f32,
    tile_size_logical_px: f32,
    last_active_tex_gen: u64,
}

impl LumaViewSession {
    pub fn new(display_space: DisplayColorSpace, wakeup: Option<WakeupCallback>) -> Self {
        Self {
            catalog: CatalogController::new(display_space, wakeup),
            view_mode: ViewMode::Single,
            zoom_mode: ZoomMode::FitToWindow,
            pan_x_px: 0.0,
            pan_y_px: 0.0,
            viewport_w_px: 1280.0,
            viewport_h_px: 800.0,
            device_pixel_ratio: 1.0,
            upscale_small_images: false,
            filmstrip_scroll_px: 0.0,
            tile_scroll_px: 0.0,
            tile_size_logical_px: 180.0,
            last_active_tex_gen: 0,
        }
    }

    pub fn set_wakeup_callback(&self, wakeup: Option<WakeupCallback>) {
        self.catalog.set_wakeup_callback(wakeup);
    }

    pub fn set_viewport(&mut self, width_px: f32, height_px: f32, dpr: f32) {
        let w = width_px.max(1.0);
        let h = height_px.max(1.0);
        let d = dpr.clamp(0.5, 4.0);
        if (self.viewport_w_px - w).abs() < 0.5
            && (self.viewport_h_px - h).abs() < 0.5
            && (self.device_pixel_ratio - d).abs() < 1e-4
        {
            return;
        }
        self.viewport_w_px = w;
        self.viewport_h_px = h;
        self.device_pixel_ratio = d;
        self.clamp_pan();
        self.clamp_scrolls();
    }

    pub fn viewport_size_px(&self) -> (f32, f32) {
        (self.viewport_w_px, self.viewport_h_px)
    }

    pub fn device_pixel_ratio(&self) -> f32 {
        self.device_pixel_ratio
    }

    pub fn view_mode(&self) -> ViewMode {
        self.view_mode
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        if matches!(mode, ViewMode::Filmstrip | ViewMode::TileGrid) {
            self.catalog.ensure_directory_scanned();
            self.ensure_active_visible_in_filmstrip();
            self.ensure_active_visible_in_grid();
            self.request_visible_thumbnails_auto();
        }
        self.clamp_pan();
        self.clamp_scrolls();
    }

    pub fn upscale_small_images(&self) -> bool {
        self.upscale_small_images
    }

    pub fn set_upscale_small_images(&mut self, upscale: bool) {
        self.upscale_small_images = upscale;
        self.clamp_pan();
    }

    pub fn tile_size_logical(&self) -> f32 {
        self.tile_size_logical_px
    }

    pub fn set_tile_size_logical(&mut self, size: f32) {
        self.tile_size_logical_px = size.clamp(TILE_SIZE_MIN, TILE_SIZE_MAX);
        self.clamp_scrolls();
        if self.view_mode == ViewMode::TileGrid {
            self.request_visible_thumbnails_auto();
        }
    }

    pub fn display_space(&self) -> DisplayColorSpace {
        self.catalog.display_space()
    }

    pub fn set_display_space(&mut self, space: DisplayColorSpace) {
        self.catalog.set_display_space(space);
        if matches!(self.view_mode, ViewMode::Filmstrip | ViewMode::TileGrid) {
            self.request_visible_thumbnails_auto();
        }
    }

    /// Opens an image file. In `ViewMode::Single`, strictly avoids scanning its parent directory.
    pub fn open_file(&mut self, path: impl AsRef<Path>) {
        let scan_now = matches!(self.view_mode, ViewMode::Filmstrip | ViewMode::TileGrid);
        self.zoom_mode = ZoomMode::FitToWindow;
        self.pan_x_px = 0.0;
        self.pan_y_px = 0.0;
        self.filmstrip_scroll_px = 0.0;
        self.tile_scroll_px = 0.0;
        self.catalog.open_file(path, scan_now);
        if scan_now {
            self.request_visible_thumbnails_auto();
        }
    }

    /// Explicitly opens a folder and switches to `TileGrid` if currently empty/single.
    pub fn open_directory(&mut self, dir: impl AsRef<Path>) -> Result<usize, CatalogErrorCode> {
        self.zoom_mode = ZoomMode::FitToWindow;
        self.filmstrip_scroll_px = 0.0;
        self.tile_scroll_px = 0.0;
        let count = self.catalog.open_directory(dir)?;
        if matches!(self.view_mode, ViewMode::Filmstrip | ViewMode::TileGrid) {
            self.request_visible_thumbnails_auto();
        }
        Ok(count)
    }

    pub fn poll_events(&mut self) -> bool {
        let changed = self.catalog.poll_results();
        if let Some(img) = self.catalog.active_image()
            && img.texture_generation != self.last_active_tex_gen
        {
            self.last_active_tex_gen = img.texture_generation;
            self.clamp_pan();
        }
        changed
    }

    pub fn catalog(&self) -> &CatalogController {
        &self.catalog
    }

    pub fn active_image(&self) -> Option<&ActiveImageState> {
        self.catalog.active_image()
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        self.catalog.entries()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.catalog.current_index()
    }

    pub fn is_directory_scanned(&self) -> bool {
        self.catalog.is_directory_scanned()
    }

    pub fn get_thumbnail(&self, index: usize) -> Option<&ThumbnailData> {
        self.catalog.get_thumbnail(index)
    }

    pub fn request_visible_thumbnails(&mut self, first: usize, last: usize) {
        self.catalog.request_visible_thumbnails(first, last);
    }

    pub fn clear_disk_thumbnail_cache(&self) {
        self.catalog.clear_disk_thumbnail_cache();
    }

    pub fn next_image(&mut self) -> bool {
        if self.catalog.next_image() {
            self.reset_view_for_new_image();
            true
        } else {
            false
        }
    }

    pub fn prev_image(&mut self) -> bool {
        if self.catalog.prev_image() {
            self.reset_view_for_new_image();
            true
        } else {
            false
        }
    }

    pub fn first_image(&mut self) -> bool {
        if self.catalog.first_image() {
            self.reset_view_for_new_image();
            true
        } else {
            false
        }
    }

    pub fn last_image(&mut self) -> bool {
        if self.catalog.last_image() {
            self.reset_view_for_new_image();
            true
        } else {
            false
        }
    }

    pub fn select_index(&mut self, index: usize) -> bool {
        let preload = self.catalog.is_directory_scanned();
        if self.catalog.select_index(index, preload) {
            self.reset_view_for_new_image();
            true
        } else {
            false
        }
    }

    pub fn navigate_grid_2d(&mut self, dx: isize, dy: isize) -> bool {
        self.catalog.ensure_directory_scanned();
        let count = self.catalog.len();
        if count == 0 {
            return false;
        }
        let metrics = self.tile_grid_metrics();
        let cols = metrics.columns.max(1) as isize;
        let cur = self.catalog.current_index().unwrap_or(0) as isize;
        let target = (cur + dy * cols + dx).clamp(0, count as isize - 1) as usize;
        if target != cur as usize {
            self.select_index(target)
        } else {
            false
        }
    }

    fn reset_view_for_new_image(&mut self) {
        self.zoom_mode = ZoomMode::FitToWindow;
        self.pan_x_px = 0.0;
        self.pan_y_px = 0.0;
        self.ensure_active_visible_in_filmstrip();
        self.ensure_active_visible_in_grid();
        if matches!(self.view_mode, ViewMode::Filmstrip | ViewMode::TileGrid) {
            self.request_visible_thumbnails_auto();
        }
    }

    /// Physical pixel rectangle available for rendering the main image.
    pub fn image_canvas_rect(&self) -> RectF {
        if self.view_mode == ViewMode::Filmstrip {
            let strip_h =
                (FILMSTRIP_HEIGHT_LOGICAL * self.device_pixel_ratio).min(self.viewport_h_px * 0.4);
            RectF::new(
                0.0,
                0.0,
                self.viewport_w_px,
                (self.viewport_h_px - strip_h).max(1.0),
            )
        } else {
            RectF::new(0.0, 0.0, self.viewport_w_px, self.viewport_h_px)
        }
    }

    /// Physical pixel rectangle occupied by the bottom filmstrip in `ViewMode::Filmstrip`.
    pub fn filmstrip_rect(&self) -> Option<RectF> {
        if self.view_mode != ViewMode::Filmstrip {
            return None;
        }
        let canvas = self.image_canvas_rect();
        Some(RectF::new(
            0.0,
            canvas.h,
            self.viewport_w_px,
            (self.viewport_h_px - canvas.h).max(0.0),
        ))
    }

    pub fn is_fit_to_window(&self) -> bool {
        matches!(self.zoom_mode, ZoomMode::FitToWindow)
    }

    /// Effective zoom factor in physical screen pixels per image pixel (`1.0` = 100%).
    pub fn effective_zoom(&self) -> f32 {
        let Some(img) = self.catalog.active_image() else {
            return 1.0;
        };
        let img_w = img.display_rgba16.width.max(1) as f32;
        let img_h = img.display_rgba16.height.max(1) as f32;
        match self.zoom_mode {
            ZoomMode::FitToWindow => {
                let canvas = self.image_canvas_rect();
                let fit = (canvas.w / img_w).min(canvas.h / img_h);
                if self.upscale_small_images {
                    fit.clamp(ZOOM_MIN, ZOOM_MAX)
                } else {
                    fit.min(1.0).clamp(ZOOM_MIN, ZOOM_MAX)
                }
            }
            ZoomMode::Manual(z) => z.clamp(ZOOM_MIN, ZOOM_MAX),
        }
    }

    /// Destination rectangle of the active image in physical viewport pixels.
    pub fn image_draw_rect(&self) -> Option<RectF> {
        let img = self.catalog.active_image()?;
        let z = self.effective_zoom();
        let w = img.display_rgba16.width as f32 * z;
        let h = img.display_rgba16.height as f32 * z;
        let canvas = self.image_canvas_rect();
        if matches!(self.zoom_mode, ZoomMode::FitToWindow) {
            let x = canvas.x + (canvas.w - w) * 0.5;
            let y = canvas.y + (canvas.h - h) * 0.5;
            return Some(RectF::new(x, y, w, h));
        }
        let x = if w <= canvas.w + 0.5 {
            canvas.x + (canvas.w - w) * 0.5
        } else {
            self.pan_x_px
        };
        let y = if h <= canvas.h + 0.5 {
            canvas.y + (canvas.h - h) * 0.5
        } else {
            self.pan_y_px
        };
        Some(RectF::new(x, y, w, h))
    }

    /// Zooms around a cursor position `(cx_px, cy_px)` keeping the pixel under the cursor fixed.
    pub fn zoom_at_cursor(&mut self, wheel_steps: f32, cx_px: f32, cy_px: f32) {
        let Some(old_rect) = self.image_draw_rect() else {
            return;
        };
        let old_zoom = self.effective_zoom();
        let factor = ZOOM_WHEEL_FACTOR.powf(wheel_steps);
        let new_zoom = (old_zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        if (new_zoom - old_zoom).abs() < 1e-6 {
            return;
        }
        let ratio = new_zoom / old_zoom;
        self.pan_x_px = cx_px - (cx_px - old_rect.x) * ratio;
        self.pan_y_px = cy_px - (cy_px - old_rect.y) * ratio;
        self.zoom_mode = ZoomMode::Manual(new_zoom);
        self.clamp_pan();
    }

    pub fn zoom_step_center(&mut self, zoom_in: bool) {
        let canvas = self.image_canvas_rect();
        let old_zoom = self.effective_zoom();
        let factor = if zoom_in {
            ZOOM_STEP_FACTOR
        } else {
            1.0 / ZOOM_STEP_FACTOR
        };
        let new_zoom = (old_zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        if let Some(old_rect) = self.image_draw_rect() {
            let cx = canvas.x + canvas.w * 0.5;
            let cy = canvas.y + canvas.h * 0.5;
            let ratio = new_zoom / old_zoom;
            self.pan_x_px = cx - (cx - old_rect.x) * ratio;
            self.pan_y_px = cy - (cy - old_rect.y) * ratio;
        }
        self.zoom_mode = ZoomMode::Manual(new_zoom);
        self.clamp_pan();
    }

    pub fn set_zoom_fit(&mut self) {
        self.zoom_mode = ZoomMode::FitToWindow;
        self.pan_x_px = 0.0;
        self.pan_y_px = 0.0;
    }

    pub fn set_zoom_100(&mut self) {
        let Some(old_rect) = self.image_draw_rect() else {
            self.zoom_mode = ZoomMode::Manual(1.0);
            return;
        };
        let canvas = self.image_canvas_rect();
        let old_zoom = self.effective_zoom();
        let new_zoom = 1.0f32;
        let cx = canvas.x + canvas.w * 0.5;
        let cy = canvas.y + canvas.h * 0.5;
        let ratio = new_zoom / old_zoom;
        self.pan_x_px = cx - (cx - old_rect.x) * ratio;
        self.pan_y_px = cy - (cy - old_rect.y) * ratio;
        self.zoom_mode = ZoomMode::Manual(new_zoom);
        self.clamp_pan();
    }

    pub fn pan_by(&mut self, dx_px: f32, dy_px: f32) {
        if self.image_draw_rect().is_none() {
            return;
        }
        self.pan_x_px += dx_px;
        self.pan_y_px += dy_px;
        self.clamp_pan();
    }

    fn clamp_pan(&mut self) {
        let Some(img) = self.catalog.active_image() else {
            return;
        };
        let z = self.effective_zoom();
        let w = img.display_rgba16.width as f32 * z;
        let h = img.display_rgba16.height as f32 * z;
        let canvas = self.image_canvas_rect();
        if w <= canvas.w + 0.5 {
            self.pan_x_px = canvas.x + (canvas.w - w) * 0.5;
        } else {
            let min_x = canvas.x + canvas.w - w;
            self.pan_x_px = self.pan_x_px.clamp(min_x, canvas.x);
        }
        if h <= canvas.h + 0.5 {
            self.pan_y_px = canvas.y + (canvas.h - h) * 0.5;
        } else {
            let min_y = canvas.y + canvas.h - h;
            self.pan_y_px = self.pan_y_px.clamp(min_y, canvas.y);
        }
    }

    // ---- Filmstrip layout ----

    fn filmstrip_item_stride(&self) -> (f32, f32, f32) {
        let pad = FILMSTRIP_PADDING_LOGICAL * self.device_pixel_ratio;
        let sb_h = FILMSTRIP_SCROLLBAR_LOGICAL * self.device_pixel_ratio;
        let strip_h = self.filmstrip_rect().map_or(0.0, |r| r.h);
        let item_size = (strip_h - sb_h - pad * 2.0).max(24.0);
        (item_size, pad, item_size + pad)
    }

    pub fn filmstrip_scroll_px(&self) -> f32 {
        self.filmstrip_scroll_px
    }

    pub fn filmstrip_metrics(&self) -> Option<FilmstripMetrics> {
        let strip = self.filmstrip_rect()?;
        let dpr = self.device_pixel_ratio;
        let (_size, pad, stride) = self.filmstrip_item_stride();
        let count = self.catalog.len();
        let content_w_px = if count == 0 {
            0.0
        } else {
            pad + (count as f32) * stride
        };
        let max_scroll_px = (content_w_px - strip.w).max(0.0);
        let sb_h = FILMSTRIP_SCROLLBAR_LOGICAL * dpr;
        let track_w = (strip.w - pad * 2.0).max(1.0);
        let track_rect = RectF::new(strip.x + pad, strip.y + strip.h - sb_h, track_w, sb_h);
        let scroll_px = self.filmstrip_scroll_px.clamp(0.0, max_scroll_px);
        let thumb_rect = if max_scroll_px > 0.5 && content_w_px > 0.0 {
            let thumb_w =
                ((strip.w / content_w_px) * track_w).clamp((36.0 * dpr).min(track_w), track_w);
            let ratio = (scroll_px / max_scroll_px).clamp(0.0, 1.0);
            let thumb_x = track_rect.x + ratio * (track_w - thumb_w);
            RectF::new(thumb_x, track_rect.y, thumb_w, sb_h)
        } else {
            RectF::new(track_rect.x, track_rect.y, 0.0, sb_h)
        };
        Some(FilmstripMetrics {
            strip_rect: strip,
            content_w_px,
            scroll_px,
            max_scroll_px,
            track_rect,
            thumb_rect,
        })
    }

    pub fn set_filmstrip_scroll(&mut self, scroll_px: f32) {
        self.filmstrip_scroll_px = scroll_px;
        self.clamp_scrolls();
        if self.view_mode == ViewMode::Filmstrip {
            self.request_visible_thumbnails_auto();
        }
    }

    pub fn scroll_filmstrip(&mut self, delta_px: f32) {
        self.filmstrip_scroll_px += delta_px;
        self.clamp_scrolls();
        if self.view_mode == ViewMode::Filmstrip {
            self.request_visible_thumbnails_auto();
        }
    }

    pub fn filmstrip_item_rect(&self, index: usize) -> Option<RectF> {
        let strip = self.filmstrip_rect()?;
        let (size, pad, stride) = self.filmstrip_item_stride();
        let x = pad + (index as f32) * stride - self.filmstrip_scroll_px;
        Some(RectF::new(x, strip.y + pad, size, size))
    }

    pub fn filmstrip_hit_test(&self, px: f32, py: f32) -> Option<usize> {
        let strip = self.filmstrip_rect()?;
        if !strip.contains(px, py) {
            return None;
        }
        let sb_h = FILMSTRIP_SCROLLBAR_LOGICAL * self.device_pixel_ratio;
        if py >= strip.y + strip.h - sb_h {
            return None;
        }
        let (_size, pad, stride) = self.filmstrip_item_stride();
        if stride <= 0.0 {
            return None;
        }
        let rel_x = px + self.filmstrip_scroll_px - pad;
        if rel_x < 0.0 {
            return None;
        }
        let idx = (rel_x / stride) as usize;
        let border = (2.0 * self.device_pixel_ratio).max(2.0);
        if idx < self.catalog.len() {
            let r = self.filmstrip_item_rect(idx)?;
            if px >= r.x - border
                && px < r.x + r.w + border
                && py >= r.y - border
                && py < r.y + r.h + border
            {
                return Some(idx);
            }
        }
        None
    }

    pub fn visible_filmstrip_range(&self) -> Option<(usize, usize)> {
        let strip = self.filmstrip_rect()?;
        let count = self.catalog.len();
        if count == 0 {
            return None;
        }
        let (_size, pad, stride) = self.filmstrip_item_stride();
        if stride <= 0.0 {
            return None;
        }
        let first = ((self.filmstrip_scroll_px - pad).max(0.0) / stride).floor() as usize;
        let last = ((self.filmstrip_scroll_px + strip.w).max(0.0) / stride).ceil() as usize;
        Some((first.min(count - 1), last.min(count - 1)))
    }

    fn ensure_active_visible_in_filmstrip(&mut self) {
        let Some(strip) = self.filmstrip_rect() else {
            return;
        };
        let Some(idx) = self.catalog.current_index() else {
            return;
        };
        let (size, pad, stride) = self.filmstrip_item_stride();
        let left = pad + (idx as f32) * stride;
        let right = left + size;
        if left < self.filmstrip_scroll_px + pad {
            self.filmstrip_scroll_px = (left - pad).max(0.0);
        } else if right > self.filmstrip_scroll_px + strip.w - pad {
            self.filmstrip_scroll_px = (right - strip.w + pad).max(0.0);
        }
        self.clamp_scrolls();
    }

    // ---- Tile grid layout ----

    pub fn tile_scroll_px(&self) -> f32 {
        self.tile_scroll_px
    }

    pub fn tile_grid_metrics(&self) -> TileGridMetrics {
        let dpr = self.device_pixel_ratio;
        let gap = TILE_GAP_LOGICAL * dpr;
        let margin = TILE_MARGIN_LOGICAL * dpr;
        let label_h = TILE_LABEL_HEIGHT_LOGICAL * dpr;
        let sb_w = TILE_SCROLLBAR_LOGICAL * dpr;
        let desired_w = self.tile_size_logical_px * dpr;
        let usable_w = (self.viewport_w_px - margin * 2.0 - sb_w).max(desired_w);
        let columns = (((usable_w + gap) / (desired_w + gap)).floor() as usize).max(1);
        let tile_w = ((usable_w - gap * (columns.saturating_sub(1) as f32)) / columns as f32)
            .max(64.0 * dpr);
        let tile_h = (tile_w * 0.78).round();
        let cell_h = tile_h + label_h;
        let count = self.catalog.len();
        let rows = if count == 0 {
            0
        } else {
            count.div_ceil(columns)
        };
        let content_h = if rows == 0 {
            0.0
        } else {
            margin * 2.0 + (rows as f32) * cell_h + (rows.saturating_sub(1) as f32) * gap
        };
        let max_scroll_px = (content_h - self.viewport_h_px).max(0.0);

        TileGridMetrics {
            columns,
            rows,
            tile_w_px: tile_w,
            tile_h_px: tile_h,
            cell_h_px: cell_h,
            gap_px: gap,
            margin_px: margin,
            label_h_px: label_h,
            content_h_px: content_h,
            scroll_px: self.tile_scroll_px.clamp(0.0, max_scroll_px),
            max_scroll_px,
        }
    }

    pub fn tile_rect(&self, index: usize) -> Option<RectF> {
        if index >= self.catalog.len() {
            return None;
        }
        let m = self.tile_grid_metrics();
        let col = index % m.columns;
        let row = index / m.columns;
        let x = m.margin_px + (col as f32) * (m.tile_w_px + m.gap_px);
        let y = m.margin_px + (row as f32) * (m.cell_h_px + m.gap_px) - self.tile_scroll_px;
        Some(RectF::new(x, y, m.tile_w_px, m.tile_h_px))
    }

    pub fn tile_cell_rect(&self, index: usize) -> Option<RectF> {
        let r = self.tile_rect(index)?;
        let m = self.tile_grid_metrics();
        Some(RectF::new(r.x, r.y, r.w, m.cell_h_px))
    }

    pub fn tile_hit_test(&self, px: f32, py: f32) -> Option<usize> {
        let (first, last) = self.visible_tile_range()?;
        for idx in first..=last {
            if let Some(cell) = self.tile_cell_rect(idx)
                && cell.contains(px, py)
            {
                return Some(idx);
            }
        }
        None
    }

    pub fn visible_tile_range(&self) -> Option<(usize, usize)> {
        let count = self.catalog.len();
        if count == 0 {
            return None;
        }
        let m = self.tile_grid_metrics();
        let stride_y = (m.cell_h_px + m.gap_px).max(1.0);
        let first_row = ((self.tile_scroll_px - m.margin_px).max(0.0) / stride_y).floor() as usize;
        let last_row =
            ((self.tile_scroll_px + self.viewport_h_px).max(0.0) / stride_y).ceil() as usize;
        let first = (first_row * m.columns).min(count - 1);
        let last = ((last_row + 1) * m.columns)
            .saturating_sub(1)
            .min(count - 1);
        Some((first, last))
    }

    pub fn set_grid_scroll(&mut self, scroll_px: f32) {
        self.tile_scroll_px = scroll_px;
        self.clamp_scrolls();
        if self.view_mode == ViewMode::TileGrid {
            self.request_visible_thumbnails_auto();
        }
    }

    pub fn scroll_grid(&mut self, delta_px: f32) {
        self.tile_scroll_px += delta_px;
        self.clamp_scrolls();
        if self.view_mode == ViewMode::TileGrid {
            self.request_visible_thumbnails_auto();
        }
    }

    fn ensure_active_visible_in_grid(&mut self) {
        if self.view_mode != ViewMode::TileGrid {
            return;
        }
        let Some(idx) = self.catalog.current_index() else {
            return;
        };
        let m = self.tile_grid_metrics();
        let row = idx / m.columns;
        let top = m.margin_px + (row as f32) * (m.cell_h_px + m.gap_px);
        let bottom = top + m.cell_h_px;
        if top < self.tile_scroll_px + m.margin_px {
            self.tile_scroll_px = (top - m.margin_px).max(0.0);
        } else if bottom > self.tile_scroll_px + self.viewport_h_px - m.margin_px {
            self.tile_scroll_px = (bottom - self.viewport_h_px + m.margin_px).max(0.0);
        }
        self.clamp_scrolls();
    }

    fn clamp_scrolls(&mut self) {
        if let Some(strip) = self.filmstrip_rect() {
            let (_size, pad, stride) = self.filmstrip_item_stride();
            let content_w = pad + (self.catalog.len() as f32) * stride;
            let max_scroll = (content_w - strip.w).max(0.0);
            self.filmstrip_scroll_px = self.filmstrip_scroll_px.clamp(0.0, max_scroll);
        }
        let m = self.tile_grid_metrics();
        let max_tile_scroll = (m.content_h_px - self.viewport_h_px).max(0.0);
        self.tile_scroll_px = self.tile_scroll_px.clamp(0.0, max_tile_scroll);
    }

    fn request_visible_thumbnails_auto(&mut self) {
        let range = match self.view_mode {
            ViewMode::Single => return,
            ViewMode::Filmstrip => self.visible_filmstrip_range(),
            ViewMode::TileGrid => self.visible_tile_range(),
        };
        if let Some((first, last)) = range {
            // Prefetch a small margin past the viewport edge.
            let lo = first.saturating_sub(4);
            let hi = last.saturating_add(6);
            self.catalog.request_visible_thumbnails(lo, hi);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn make_bmp(w: u32, h: u32) -> Vec<u8> {
        let row_bytes = (w * 3).div_ceil(4) * 4;
        let data_size = row_bytes * h;
        let mut out = Vec::with_capacity(54 + data_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(54 + data_size).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(h as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.resize(54 + data_size as usize, 128);
        out
    }

    #[test]
    fn cursor_anchored_zoom_keeps_point_under_cursor_invariant() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.bmp");
        std::fs::write(&path, make_bmp(2000, 1000)).unwrap();

        let mut session = LumaViewSession::new(DisplayColorSpace::Srgb, None);
        session.set_viewport(1000.0, 800.0, 1.0);
        session.open_file(&path);

        let deadline = Instant::now() + Duration::from_secs(3);
        while session.active_image().is_none() && Instant::now() < deadline {
            session.poll_events();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.active_image().is_some());
        assert!(!session.is_directory_scanned());

        let cursor_x = 320.0f32;
        let cursor_y = 400.0f32;
        // Zoom in first so the image exceeds the viewport and pan is unconstrained.
        session.set_zoom_100();
        let rect_before = session.image_draw_rect().unwrap();
        let z_before = session.effective_zoom();
        let img_x_before = (cursor_x - rect_before.x) / z_before;
        let img_y_before = (cursor_y - rect_before.y) / z_before;

        session.zoom_at_cursor(3.0, cursor_x, cursor_y);
        let rect_after = session.image_draw_rect().unwrap();
        let z_after = session.effective_zoom();
        let img_x_after = (cursor_x - rect_after.x) / z_after;
        let img_y_after = (cursor_y - rect_after.y) / z_after;

        assert!((img_x_before - img_x_after).abs() < 0.5);
        assert!((img_y_before - img_y_after).abs() < 0.5);
    }

    #[test]
    fn fit_to_window_is_centered_with_fractional_dpr() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.bmp");
        std::fs::write(&path, make_bmp(6000, 4000)).unwrap();

        let mut session = LumaViewSession::new(DisplayColorSpace::Srgb, None);
        session.set_viewport(1280.0 * 1.5, 820.0 * 1.5, 1.5);
        session.open_file(&path);

        let deadline = Instant::now() + Duration::from_secs(3);
        while session.active_image().is_none() && Instant::now() < deadline {
            session.poll_events();
            std::thread::sleep(Duration::from_millis(5));
        }
        let rect = session.image_draw_rect().unwrap();
        let canvas = session.image_canvas_rect();
        assert!(((rect.x + rect.w * 0.5) - (canvas.x + canvas.w * 0.5)).abs() < 0.5);
        assert!(((rect.y + rect.h * 0.5) - (canvas.y + canvas.h * 0.5)).abs() < 0.5);
    }

    #[test]
    fn filmstrip_and_grid_scroll_metrics_clamp_correctly() {
        let dir = tempfile::tempdir().unwrap();
        let bmp = make_bmp(32, 24);
        for i in 0..40 {
            std::fs::write(dir.path().join(format!("img_{i:02}.bmp")), &bmp).unwrap();
        }

        let mut session = LumaViewSession::new(DisplayColorSpace::Srgb, None);
        session.set_viewport(800.0, 500.0, 1.0);
        session.open_directory(dir.path()).unwrap();

        // Filmstrip scrollbar metrics and clamping
        session.set_view_mode(ViewMode::Filmstrip);
        let fm0 = session.filmstrip_metrics().unwrap();
        assert!(fm0.max_scroll_px > 0.0);
        assert!((fm0.scroll_px - 0.0).abs() < 1e-3);
        assert!((fm0.thumb_rect.x - fm0.track_rect.x).abs() < 1e-3);

        session.set_filmstrip_scroll(fm0.max_scroll_px + 5000.0);
        let fm_end = session.filmstrip_metrics().unwrap();
        assert!((fm_end.scroll_px - fm_end.max_scroll_px).abs() < 1e-3);
        assert!(
            ((fm_end.thumb_rect.x + fm_end.thumb_rect.w)
                - (fm_end.track_rect.x + fm_end.track_rect.w))
                .abs()
                < 0.5
        );

        session.set_filmstrip_scroll(-100.0);
        assert!((session.filmstrip_scroll_px() - 0.0).abs() < 1e-3);

        // Tile grid scrollbar metrics and clamping
        session.set_view_mode(ViewMode::TileGrid);
        let gm0 = session.tile_grid_metrics();
        assert!(gm0.max_scroll_px > 0.0);
        assert!((gm0.scroll_px - 0.0).abs() < 1e-3);

        session.set_grid_scroll(gm0.max_scroll_px + 5000.0);
        let gm_end = session.tile_grid_metrics();
        assert!((gm_end.scroll_px - gm_end.max_scroll_px).abs() < 1e-3);

        session.set_grid_scroll(-200.0);
        assert!((session.tile_scroll_px() - 0.0).abs() < 1e-3);
    }
}
