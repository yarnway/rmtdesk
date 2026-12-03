#ifndef RMTDESK_HAL_H
#define RMTDESK_HAL_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Unified Cross-Platform HAL Error Codes */
#define RMTDESK_OK              0
#define RMTDESK_ERR_INVALID_ARG -1
#define RMTDESK_ERR_NO_FRAME    -2
#define RMTDESK_ERR_ACCESS_LOST -3
#define RMTDESK_ERR_CODEC       -4
#define RMTDESK_ERR_PLATFORM    -5
#define RMTDESK_ERR_NEED_MORE   -6
#define RMTDESK_ERR_OOM         -7

/* Capture Backends */
#define RMTDESK_CAP_DXGI           1
#define RMTDESK_CAP_GDI            2
#define RMTDESK_CAP_SCREENCAPTURE  3

#define RMTDESK_MONITOR_ALL        0xFFFFFFFFu

/* Shortcut IDs */
#define RMTDESK_SHORTCUT_ESCAPE         1
#define RMTDESK_SHORTCUT_ALT_TAB        2
#define RMTDESK_SHORTCUT_WIN_D          3
#define RMTDESK_SHORTCUT_CTRL_SHIFT_ESC 4
#define RMTDESK_SHORTCUT_LOCK_SCREEN    5
#define RMTDESK_SHORTCUT_FILE_EXPLORER  6

/* Standard Audio Format: 48 kHz, Stereo (2ch), 16-bit signed PCM */
#define RMTDESK_AUDIO_SAMPLE_RATE 48000
#define RMTDESK_AUDIO_CHANNELS    2

typedef struct RmtdeskMonitorInfo {
    uint32_t index;
    int32_t left;
    int32_t top;
    uint32_t width;
    uint32_t height;
    int32_t is_primary;
    char name[64];
} RmtdeskMonitorInfo;

/* --- Display enumeration --- */
int32_t rmtdesk_enum_monitors(RmtdeskMonitorInfo* out_list, uint32_t max_count, uint32_t* out_count);
void rmtdesk_get_virtual_screen(int32_t* left, int32_t* top, int32_t* width, int32_t* height);

/* --- Desktop Capture (Windows: DXGI+GDI, macOS: ScreenCaptureKit/CGDisplay) --- */
typedef struct RmtdeskCapturer RmtdeskCapturer;

RmtdeskCapturer* rmtdesk_capture_create(uint32_t monitor_index);
void rmtdesk_capture_destroy(RmtdeskCapturer* cap);
int32_t rmtdesk_capture_backend(const RmtdeskCapturer* cap);
void rmtdesk_capture_dimensions(const RmtdeskCapturer* cap, uint32_t* width, uint32_t* height);
int32_t rmtdesk_capture_frame(
    RmtdeskCapturer* cap,
    uint32_t timeout_ms,
    int32_t refresh_if_idle,
    uint8_t** out_bgra,
    uint32_t* out_width,
    uint32_t* out_height,
    uint32_t* out_stride
);

/* --- Hardware/Low-Latency H.264 Codec (Windows: MF Async HW/SW, macOS: VideoToolbox) --- */
typedef struct RmtdeskH264Encoder RmtdeskH264Encoder;
typedef struct RmtdeskH264Decoder RmtdeskH264Decoder;

RmtdeskH264Encoder* rmtdesk_h264_encoder_create(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_bps);
void rmtdesk_h264_encoder_destroy(RmtdeskH264Encoder* enc);
int32_t rmtdesk_h264_encoder_is_hardware(const RmtdeskH264Encoder* enc);
int32_t rmtdesk_h264_encoder_name(const RmtdeskH264Encoder* enc, char* buf, uint32_t cap);
int32_t rmtdesk_h264_encoder_set_bitrate(RmtdeskH264Encoder* enc, uint32_t bitrate_bps);
int32_t rmtdesk_h264_encoder_encode_bgra(
    RmtdeskH264Encoder* enc,
    const uint8_t* bgra,
    uint32_t src_width,
    uint32_t src_height,
    uint32_t src_stride,
    int64_t timestamp_100ns,
    int32_t force_keyframe,
    uint8_t** out_data,
    uint32_t* out_len,
    int32_t* out_is_keyframe
);

RmtdeskH264Decoder* rmtdesk_h264_decoder_create(void);
void rmtdesk_h264_decoder_destroy(RmtdeskH264Decoder* dec);
int32_t rmtdesk_h264_decoder_decode_rgba(
    RmtdeskH264Decoder* dec,
    const uint8_t* h264_data,
    uint32_t h264_len,
    int64_t timestamp_100ns,
    uint8_t** out_rgba,
    uint32_t* out_width,
    uint32_t* out_height
);

/* --- System Loopback Audio Capture & Low-Latency Playback (Windows WASAPI) --- */
typedef struct RmtdeskAudioCapturer RmtdeskAudioCapturer;
typedef struct RmtdeskAudioPlayer RmtdeskAudioPlayer;

RmtdeskAudioCapturer* rmtdesk_audio_capture_create(void);
void rmtdesk_audio_capture_destroy(RmtdeskAudioCapturer* cap);
int32_t rmtdesk_audio_capture_read(
    RmtdeskAudioCapturer* cap,
    int16_t* out_samples,
    uint32_t max_frames,
    uint32_t* out_frames
);

RmtdeskAudioPlayer* rmtdesk_audio_player_create(void);
void rmtdesk_audio_player_destroy(RmtdeskAudioPlayer* player);
int32_t rmtdesk_audio_player_write(
    RmtdeskAudioPlayer* player,
    const int16_t* samples,
    uint32_t frame_count,
    float volume
);

/* --- OS Input Injection (Windows: SendInput, macOS: CGEventPost) --- */
typedef struct RmtdeskInputState RmtdeskInputState;

RmtdeskInputState* rmtdesk_input_create(void);
void rmtdesk_input_destroy(RmtdeskInputState* st);
void rmtdesk_input_set_enabled(RmtdeskInputState* st, int32_t enabled);
void rmtdesk_input_set_monitor_rect(RmtdeskInputState* st, int32_t left, int32_t top, uint32_t width, uint32_t height);
void rmtdesk_input_release_all(RmtdeskInputState* st);
int32_t rmtdesk_input_mouse_move(RmtdeskInputState* st, float nx, float ny);
int32_t rmtdesk_input_mouse_move_relative(RmtdeskInputState* st, int32_t dx, int32_t dy);
int32_t rmtdesk_input_mouse_button(RmtdeskInputState* st, uint8_t button, int32_t pressed, float nx, float ny);
int32_t rmtdesk_input_mouse_wheel(RmtdeskInputState* st, int32_t delta_x, int32_t delta_y, float nx, float ny);
int32_t rmtdesk_input_key(RmtdeskInputState* st, uint16_t vk, int32_t extended, int32_t pressed);
int32_t rmtdesk_input_shortcut(RmtdeskInputState* st, uint32_t shortcut_id);

/* --- Platform Services (DPI, Single-Instance, Keystore/DPAPI, Clipboard) --- */
void rmtdesk_init_dpi_awareness(void);
void* rmtdesk_single_instance_acquire(const char* mutex_name);
void rmtdesk_single_instance_release(void* handle);
int32_t rmtdesk_activate_existing_window(const char* title_substring);
int32_t rmtdesk_window_set_visible(const char* title_substring, int32_t visible);
int32_t rmtdesk_window_post_close(const char* title_substring);
void rmtdesk_show_error_dialog(const char* title_utf8, const char* message_utf8);
int32_t rmtdesk_pick_file_utf8(char* out_path, uint32_t cap);
int32_t rmtdesk_pick_folder_utf8(const char* initial_path, char* out_path, uint32_t cap);
int32_t rmtdesk_open_folder(const char* path_utf8);
int32_t rmtdesk_open_url(const char* url_utf8);
int32_t rmtdesk_launch_msi_installer(const char* msi_path_utf8);
int32_t rmtdesk_autostart_get(void);
int32_t rmtdesk_autostart_set(int32_t enable);
int32_t rmtdesk_set_prevent_sleep(int32_t enable);

/* --- Native System Tray (Windows Shell_NotifyIconW / macOS NSStatusItem) --- */
#define RMTDESK_TRAY_EVENT_SHOW    1
#define RMTDESK_TRAY_EVENT_COPY_ID 2
#define RMTDESK_TRAY_EVENT_QUIT    3

typedef void (*RmtdeskTrayCallback)(int32_t event_id, void* user_data);
typedef struct RmtdeskTray RmtdeskTray;

RmtdeskTray* rmtdesk_tray_create(
    const uint8_t* icon_rgba,
    uint32_t icon_size,
    const char* tooltip_utf8,
    RmtdeskTrayCallback cb,
    void* user_data
);
void rmtdesk_tray_set_tooltip(RmtdeskTray* tray, const char* tooltip_utf8);
void rmtdesk_tray_set_menu_labels(RmtdeskTray* tray, const char* open, const char* copy_id, const char* quit);
void rmtdesk_tray_destroy(RmtdeskTray* tray);

/* --- Native HTTPS Client for Online Update Checks & MSI Downloads (Windows WinHTTP) --- */
typedef void (*RmtdeskDownloadProgressCb)(uint64_t downloaded, uint64_t total, void* user_data);
/* Resolve the current system HTTP proxy. NULL output means a direct route. */
int32_t rmtdesk_system_http_proxy(const char* url_utf8, char** out_proxy);
int32_t rmtdesk_http_get_utf8(
    const char* url_utf8,
    const char* user_agent_utf8,
    int32_t use_system_proxy,
    char** out_body,
    uint32_t* out_len
);
int32_t rmtdesk_http_download_file(
    const char* url_utf8,
    const char* user_agent_utf8,
    int32_t use_system_proxy,
    const char* dest_path_utf8,
    RmtdeskDownloadProgressCb progress_cb,
    void* user_data
);
int32_t rmtdesk_secret_protect(const uint8_t* plain, uint32_t plain_len, uint8_t** out_cipher, uint32_t* out_len);
int32_t rmtdesk_secret_unprotect(const uint8_t* cipher, uint32_t cipher_len, uint8_t** out_plain, uint32_t* out_len);
void rmtdesk_free(void* ptr);
uint32_t rmtdesk_clipboard_sequence(void);
int32_t rmtdesk_clipboard_set_utf8(const char* utf8_text);
int32_t rmtdesk_clipboard_get_utf8(char** out_utf8);
int32_t rmtdesk_get_computer_name_utf8(char* buf, uint32_t cap);
int32_t rmtdesk_get_local_appdata_utf8(char* buf, uint32_t cap);

#ifdef __cplusplus
}
#endif

#endif /* RMTDESK_HAL_H */
