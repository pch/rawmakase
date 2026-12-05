#ifndef RAWMAKASE_MACOS_FFI_H
#define RAWMAKASE_MACOS_FFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define RM_ABI_VERSION 2u

/* Return status codes for every FFI entry point. */
#define RM_STATUS_OK 0
#define RM_STATUS_NULL_ARG 1
#define RM_STATUS_WRONG_THREAD 2
#define RM_STATUS_REENTRANT 3
#define RM_STATUS_PANIC 4
#define RM_STATUS_POISONED 5
#define RM_STATUS_ERROR 6
#define RM_STATUS_UNSUPPORTED 7

/* Quit decisions returned by close-guard and tick APIs. */
#define RM_QUIT_NONE 0u
#define RM_QUIT_ALLOW 1u
#define RM_QUIT_EXIT_NOW 2u
#define RM_QUIT_DEFER_CONFIRM_QUIT 3u
#define RM_QUIT_DEFER_PENDING_WORK 4u

/* Dirty mask flags reported by rm_app_tick. */
#define RM_DIRTY_WORKSPACE (1u << 0)
#define RM_DIRTY_LIBRARY (1u << 1)
#define RM_DIRTY_LIBRARY_THUMBS (1u << 2)
#define RM_DIRTY_DEVELOP_PARAMS (1u << 3)
#define RM_DIRTY_DEVELOP_SURFACE (1u << 4)
#define RM_DIRTY_STATUS (1u << 5)
#define RM_DIRTY_CLOSE_GUARD (1u << 6)
#define RM_DIRTY_HOST_DIALOGS (1u << 7)
#define RM_DIRTY_MENUS (1u << 8)
#define RM_DIRTY_SCOPES (1u << 9)
#define RM_DIRTY_LIBRARY_SIDEBAR (1u << 10)
#define RM_DIRTY_DEVELOP_PANELS (1u << 11)

/* ScreenPreview slot selectors. */
#define RM_SCREEN_SLOT_COMPARE 0u
#define RM_SCREEN_SLOT_SURVEY 1u

/* DialogOrigin variants. */
#define RM_DIALOG_ORIGIN_MAIN_WINDOW 0u
#define RM_DIALOG_ORIGIN_PREFERENCES_WINDOW 1u

/* Basic Develop parameter selectors for Milestone 1. */
#define RM_PARAM_EXPOSURE 0u
#define RM_PARAM_TEMPERATURE 1u
#define RM_PARAM_TINT 2u
#define RM_PARAM_CONTRAST 3u

/* Opaque main-thread-affine handle wrapping AppCore + Metal presenter. */
typedef struct RmApp RmApp;

typedef void (*RmWakeCallback)(void *ctx);
typedef void (*RmTestReentryCallback)(void *ctx);

/* ABI layout probe checked by AbiLayoutTests.swift against Swift MemoryLayout. */
typedef struct RmAbiLayoutInfo {
    uint32_t abi_version;
    uint32_t host_state_size;
    uint32_t host_state_align;
    uint32_t host_state_off_visible;
    uint32_t host_state_off_display_hdr_current;
    uint32_t tick_outcome_size;
    uint32_t tick_outcome_align;
    uint32_t tick_outcome_off_quit_decision;
    uint32_t tick_outcome_off_next_deadline_ns;
    uint32_t bytes_size;
    uint32_t bytes_align;
    uint32_t image_buffer_size;
    uint32_t image_buffer_align;
    uint32_t image_buffer_off_generation;
    uint32_t image_buffer_off_owner;
    uint32_t viewport_config_size;
    uint32_t viewport_config_align;
    uint32_t histogram_data_size;
    uint32_t histogram_data_align;
    uint32_t histogram_data_off_hdr_bins;
    uint32_t histogram_data_off_revision;
} RmAbiLayoutInfo;

/* Host snapshot passed into rm_app_tick. */
typedef struct RmHostState {
    uint64_t now_ns;
    bool visible;
    bool focused;
    bool pointer_down;
    bool text_focused;
    bool fullscreen;
    uint8_t _pad0[3];
    float display_hdr_current;
    float display_hdr_potential;
    float backing_scale;
} RmHostState;

/* Outcome returned by rm_app_tick. */
typedef struct RmTickOutcome {
    uint32_t dirty_mask;
    uint32_t quit_decision;
    bool schedule_immediate;
    bool has_next_deadline;
    bool has_pending_quit_work;
    uint8_t _pad0;
    uint64_t next_deadline_ns;
} RmTickOutcome;

/* Heap-allocated UTF-8 byte slice owned by caller until rm_bytes_free. */
typedef struct RmBytes {
    uint8_t *ptr;
    size_t len;
    size_t cap;
} RmBytes;

/* Zero-copy RGBA8 image buffer backed by an Arc<OwnedPixels>.
 * Swift wraps `pixels` in CGDataProvider and passes `rm_buffer_release` + `owner`. */
typedef struct RmImageBuffer {
    const uint8_t *pixels;
    size_t len;
    uint32_t width;
    uint32_t height;
    uint32_t bytes_per_row;
    uint32_t _pad0;
    uint64_t generation;
    void *owner;
} RmImageBuffer;

/* Viewport resize/color configuration for CAMetalLayer present. */
typedef struct RmViewportConfig {
    uint32_t width_px;
    uint32_t height_px;
    float backing_scale;
    float hdr_current;
    float hdr_potential;
    bool in_live_resize;
    uint8_t _pad0[3];
} RmViewportConfig;

/* POD histogram payload for Develop Histogram & Tone Curve input histogram. */
typedef struct RmHistogramData {
    uint32_t r[256];
    uint32_t g[256];
    uint32_t b[256];
    uint32_t luma[256];
    uint32_t hdr_r[256];
    uint32_t hdr_g[256];
    uint32_t hdr_b[256];
    uint32_t hdr_luma[256];
    uint32_t hdr_bins;
    float hdr_stops;
    float hdr_headroom_stops;
    bool hdr_active;
    bool shadow_clip;
    bool highlight_clip;
    uint8_t _pad0;
    uint64_t revision;
} RmHistogramData;

/* ABI & lifecycle */
void rm_abi_layout_info(RmAbiLayoutInfo *out);

/* Desktop CLI pre-AppKit dispatch:
 * Returns 1 if the process was handled (updates intercept / thumbnail / CLI subcommand)
 * and should exit with *out_exit_code; returns 0 to launch the GUI. */
int32_t rm_cli_try_run(int32_t argc, const char *const *argv, int32_t *out_exit_code);

int32_t rm_app_create(
    RmWakeCallback wake_cb,
    void *wake_ctx,
    const char *session_file_utf8,
    bool isolated_test,
    RmApp **out_app
);
void rm_app_destroy(RmApp *app);
void rm_app_emergency_cleanup(RmApp *app);
int32_t rm_app_last_error(RmApp *app, RmBytes *out_utf8);

/* Tick & snapshots */
int32_t rm_app_tick(RmApp *app, const RmHostState *host, RmTickOutcome *out_outcome);
int32_t rm_app_snapshot_json(RmApp *app, RmBytes *out_json);
void rm_bytes_free(RmBytes bytes);
void rm_buffer_release(void *owner);

/* Library windowed queries & thumbnails */
int32_t rm_library_visible_count(RmApp *app, uint64_t *out_count);
int32_t rm_library_fetch_range_json(
    RmApp *app,
    uint64_t offset,
    uint64_t limit,
    RmBytes *out_json
);
int32_t rm_library_set_grid_demand(
    RmApp *app,
    const int64_t *photo_ids,
    size_t count,
    uint32_t target_edge_px
);
int32_t rm_library_set_filmstrip_demand(
    RmApp *app,
    const int64_t *photo_ids,
    size_t count,
    uint32_t target_edge_px
);
int32_t rm_library_select_photo(RmApp *app, int64_t photo_id);
int32_t rm_library_thumbnail_rgba8(
    RmApp *app,
    int64_t photo_id,
    RmImageBuffer *out_buf
);
int32_t rm_library_set_screen_demand(
    RmApp *app,
    uint32_t slot,
    const int64_t *photo_ids,
    size_t count,
    uint32_t edge_px
);
int32_t rm_library_screen_rgba8(
    RmApp *app,
    uint32_t slot,
    int64_t photo_id,
    uint32_t edge_px,
    RmImageBuffer *out_buf
);
int32_t rm_library_sidebar_json(RmApp *app, RmBytes *out_json);

/* Catalog & host dialogs */
int32_t rm_catalog_prompt_open(RmApp *app, uint32_t origin);
int32_t rm_catalog_prompt_create(RmApp *app, uint32_t origin);
int32_t rm_catalog_prompt_add_folder(RmApp *app, uint32_t origin);
int32_t rm_catalog_open_path(RmApp *app, const char *path_utf8, bool create);
int32_t rm_catalog_add_folder_path(RmApp *app, const char *path_utf8);
int32_t rm_take_host_dialogs_json(RmApp *app, RmBytes *out_json);
int32_t rm_complete_host_dialog_json(
    RmApp *app,
    uint64_t dialog_id,
    const char *result_json_utf8
);

/* Develop & Metal viewport */
int32_t rm_develop_open_photo(RmApp *app, int64_t photo_id);
int32_t rm_develop_back_to_library(RmApp *app);
int32_t rm_develop_set_param(RmApp *app, uint32_t param, float value);
int32_t rm_develop_gesture_update(
    RmApp *app,
    uint64_t gesture_id,
    uint32_t param,
    float value
);
int32_t rm_develop_set_param_by_name(
    RmApp *app,
    const char *name_utf8,
    float value
);
int32_t rm_develop_gesture_update_by_name(
    RmApp *app,
    uint64_t gesture_id,
    const char *name_utf8,
    float value
);
int32_t rm_develop_gesture_end(RmApp *app, uint64_t gesture_id);
int32_t rm_develop_gesture_cancel(RmApp *app, uint64_t gesture_id);
int32_t rm_develop_undo(RmApp *app);
int32_t rm_develop_redo(RmApp *app);
int32_t rm_develop_set_sdr_preview(RmApp *app, bool enabled);
int32_t rm_develop_inspector_json(RmApp *app, RmBytes *out_json);
int32_t rm_develop_sidebar_json(RmApp *app, RmBytes *out_json);
int32_t rm_develop_histogram(RmApp *app, RmHistogramData *out_data);
int32_t rm_develop_curve_histogram(RmApp *app, RmHistogramData *out_data);
int32_t rm_develop_vectorscope_rgba8(RmApp *app, RmImageBuffer *out_buf);
int32_t rm_dispatch_json(RmApp *app, const char *command_json_utf8);
int32_t rm_dispatch_key_event(
    RmApp *app,
    const char *key_name_utf8,
    const char *physical_utf8,
    bool cmd,
    bool ctrl,
    bool alt,
    bool shift,
    bool is_repeat,
    bool text_focused,
    bool *out_handled
);
int32_t rm_viewport_attach_layer(RmApp *app, void *ca_metal_layer);
int32_t rm_viewport_detach_layer(RmApp *app);
int32_t rm_viewport_configure_and_present(
    RmApp *app,
    const RmViewportConfig *cfg
);
int32_t rm_viewport_snapshot_rgba8(
    RmApp *app,
    uint32_t width_px,
    uint32_t height_px,
    RmImageBuffer *out_buf
);

/* Native menus & keymap sync */
int32_t rm_menu_state_json(
    RmApp *app,
    bool text_focused,
    bool workspace_modal,
    bool fullscreen,
    RmBytes *out_json
);
int32_t rm_menu_invoke(RmApp *app, const char *action_name_utf8);

/* Close guard & bounded exit */
int32_t rm_app_has_pending_quit_work(RmApp *app, bool *out_pending);
int32_t rm_app_request_close(RmApp *app, uint64_t now_ns, uint32_t *out_decision);
int32_t rm_app_answer_quit(RmApp *app, bool quit, uint32_t *out_decision);
int32_t rm_app_close_anyway(RmApp *app, uint32_t *out_decision);
int32_t rm_app_close_without_saving(RmApp *app, uint32_t *out_decision);
int32_t rm_app_keep_editing(RmApp *app);
int32_t rm_app_exit(RmApp *app, uint64_t deadline_ms);

/* Deterministic test probes (used by RuntimeLifecycleTests & ScreenshotTests) */
int32_t rm_test_trigger_panic(RmApp *app);
int32_t rm_test_trigger_reentrancy(
    RmApp *app,
    RmTestReentryCallback callback,
    void *ctx
);
int32_t rm_test_seed_synthetic_catalog(
    RmApp *app,
    const char *dir_utf8,
    uint32_t photo_count
);
int32_t rm_test_seed_rich_catalog(
    RmApp *app,
    const char *dir_utf8,
    const char *dng_source_utf8
);
int32_t rm_test_begin_blocking_folder_change(RmApp *app);
int32_t rm_test_finish_blocking_work(RmApp *app);
int32_t rm_test_mark_dirty_edit(RmApp *app, float exposure);
int32_t rm_test_set_confirm_quit(RmApp *app, bool enabled);
int32_t rm_test_screen_cache_count(RmApp *app, size_t *out_count);

#ifdef __cplusplus
}
#endif

#endif /* RAWMAKASE_MACOS_FFI_H */
