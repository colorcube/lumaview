#ifndef LUMAVIEW_FFI_H
#define LUMAVIEW_FFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct LumaViewHandle LumaViewHandle;

typedef enum LumaViewDisplaySpace {
    LUMAVIEW_SPACE_SRGB = 0,
    LUMAVIEW_SPACE_DISPLAY_P3 = 1,
    LUMAVIEW_SPACE_ADOBE_RGB = 2,
    LUMAVIEW_SPACE_REC2020_SRGB = 3,
} LumaViewDisplaySpace;

typedef enum LumaViewViewMode {
    LUMAVIEW_VIEW_SINGLE = 0,
    LUMAVIEW_VIEW_FILMSTRIP = 1,
    LUMAVIEW_VIEW_TILE_GRID = 2,
} LumaViewViewMode;

typedef enum LumaViewErrorCode {
    LUMAVIEW_ERR_NONE = 0,
    LUMAVIEW_ERR_IO = 1,
    LUMAVIEW_ERR_UNSUPPORTED_FORMAT = 2,
    LUMAVIEW_ERR_RAW_REJECTED = 3,
    LUMAVIEW_ERR_DECODE_FAILED = 4,
} LumaViewErrorCode;

typedef struct LumaViewRectF {
    float x;
    float y;
    float w;
    float h;
} LumaViewRectF;

typedef struct LumaViewWaylandDiagnostics {
    bool is_wayland;
    bool protocol_supported;
    bool parametric_supported;
    bool icc_v2_v4_supported;
    bool supports_display_p3;
    bool supports_adobe_rgb;
    bool supports_bt2020;
    uint32_t output_count;
    bool any_wide_gamut_output;
    bool has_icc_output_profile;
    uint8_t detected_gamut;
    uint8_t recommended_space;
    uint8_t recommended_space_8bit;
} LumaViewWaylandDiagnostics;

typedef struct LumaViewActiveImageView {
    bool valid;
    const uint16_t* rgba16_pixels;
    uint32_t width;
    uint32_t height;
    uint64_t texture_generation;
    bool has_alpha;
    uint8_t bit_depth;
    uint8_t exif_orientation;
    uint64_t file_size;
    uint8_t display_space;
    LumaViewRectF draw_rect;
    float effective_zoom;
    bool is_fit;
} LumaViewActiveImageView;

typedef struct LumaViewThumbnailView {
    bool valid;
    const uint8_t* rgba8_pixels;
    uint32_t width;
    uint32_t height;
    uint64_t generation;
} LumaViewThumbnailView;

typedef struct LumaViewFilmstripMetrics {
    LumaViewRectF strip_rect;
    float content_w_px;
    float scroll_px;
    float max_scroll_px;
    LumaViewRectF track_rect;
    LumaViewRectF thumb_rect;
} LumaViewFilmstripMetrics;

typedef struct LumaViewTileGridMetrics {
    size_t columns;
    size_t rows;
    float tile_w_px;
    float tile_h_px;
    float cell_h_px;
    float gap_px;
    float margin_px;
    float label_h_px;
    float content_h_px;
    float scroll_px;
    float max_scroll_px;
} LumaViewTileGridMetrics;

typedef struct LumaViewStatus {
    bool has_active_image;
    bool is_loading;
    bool directory_scanned;
    size_t current_index;
    size_t total_entries;
    uint8_t view_mode;
    uint8_t display_space;
    float effective_zoom;
    bool is_fit;
    uint8_t error_code;
} LumaViewStatus;

/* Lifecycle & Wayland probe */
LumaViewWaylandDiagnostics lumaview_probe_wayland(void);
LumaViewHandle* lumaview_create(uint8_t display_space);
void lumaview_destroy(LumaViewHandle* handle);
int lumaview_wakeup_fd(const LumaViewHandle* handle);
bool lumaview_poll_events(LumaViewHandle* handle);

/* Settings & viewport */
void lumaview_set_display_space(LumaViewHandle* handle, uint8_t display_space);
void lumaview_set_viewport(LumaViewHandle* handle, float width_px, float height_px, float dpr);
void lumaview_set_view_mode(LumaViewHandle* handle, uint8_t view_mode);
uint8_t lumaview_get_view_mode(const LumaViewHandle* handle);
void lumaview_set_upscale_small_images(LumaViewHandle* handle, bool upscale);
void lumaview_set_tile_size_logical(LumaViewHandle* handle, float size_logical);
float lumaview_get_tile_size_logical(const LumaViewHandle* handle);
void lumaview_clear_disk_thumbnail_cache(const LumaViewHandle* handle);

/* Opening & navigation (lazy directory scan in Single mode!) */
bool lumaview_open_file(LumaViewHandle* handle, const char* path_utf8);
int32_t lumaview_open_directory(LumaViewHandle* handle, const char* dir_utf8);
bool lumaview_select_index(LumaViewHandle* handle, size_t index);
bool lumaview_next_image(LumaViewHandle* handle);
bool lumaview_prev_image(LumaViewHandle* handle);
bool lumaview_first_image(LumaViewHandle* handle);
bool lumaview_last_image(LumaViewHandle* handle);
bool lumaview_navigate_grid_2d(LumaViewHandle* handle, intptr_t dx, intptr_t dy);

/* Zoom & pan */
void lumaview_zoom_at_cursor(LumaViewHandle* handle, float wheel_steps, float cx_px, float cy_px);
void lumaview_zoom_step_center(LumaViewHandle* handle, bool zoom_in);
void lumaview_set_zoom_fit(LumaViewHandle* handle);
void lumaview_set_zoom_100(LumaViewHandle* handle);
void lumaview_pan_by(LumaViewHandle* handle, float dx_px, float dy_px);

/* Filmstrip & tile-grid geometry / hit-testing */
bool lumaview_filmstrip_rect(const LumaViewHandle* handle, LumaViewRectF* out_rect);
bool lumaview_filmstrip_item_rect(const LumaViewHandle* handle, size_t index, LumaViewRectF* out_rect);
bool lumaview_filmstrip_hit_test(const LumaViewHandle* handle, float px, float py, size_t* out_index);
bool lumaview_visible_filmstrip_range(const LumaViewHandle* handle, size_t* out_first, size_t* out_last);
bool lumaview_filmstrip_metrics(const LumaViewHandle* handle, LumaViewFilmstripMetrics* out_metrics);
void lumaview_set_filmstrip_scroll(LumaViewHandle* handle, float scroll_px);
void lumaview_scroll_filmstrip(LumaViewHandle* handle, float delta_px);

LumaViewTileGridMetrics lumaview_tile_grid_metrics(const LumaViewHandle* handle);
bool lumaview_tile_rect(const LumaViewHandle* handle, size_t index, LumaViewRectF* out_rect);
bool lumaview_tile_cell_rect(const LumaViewHandle* handle, size_t index, LumaViewRectF* out_rect);
bool lumaview_tile_hit_test(const LumaViewHandle* handle, float px, float py, size_t* out_index);
bool lumaview_visible_tile_range(const LumaViewHandle* handle, size_t* out_first, size_t* out_last);
void lumaview_set_grid_scroll(LumaViewHandle* handle, float scroll_px);
void lumaview_scroll_grid(LumaViewHandle* handle, float delta_px);

/* Rendering data (valid until next mutating call on the same handle) */
LumaViewStatus lumaview_get_status(const LumaViewHandle* handle);
LumaViewActiveImageView lumaview_get_active_image(const LumaViewHandle* handle);
LumaViewThumbnailView lumaview_get_thumbnail(const LumaViewHandle* handle, size_t index);
void lumaview_request_visible_thumbnails(LumaViewHandle* handle, size_t first_idx, size_t last_idx);

/* UTF-8 string getters (returns required length excluding NUL, writes NUL-terminated prefix) */
size_t lumaview_get_active_path(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_active_filename(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_active_format(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_active_profile_name(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_active_camera_model(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_active_exposure_info(const LumaViewHandle* handle, char* buf, size_t buf_len);
size_t lumaview_get_entry_filename(const LumaViewHandle* handle, size_t index, char* buf, size_t buf_len);
size_t lumaview_get_entry_path(const LumaViewHandle* handle, size_t index, char* buf, size_t buf_len);
size_t lumaview_get_last_error_detail(const LumaViewHandle* handle, char* buf, size_t buf_len);

#ifdef __cplusplus
}
#endif

#endif /* LUMAVIEW_FFI_H */
