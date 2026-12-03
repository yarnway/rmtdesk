use std::ffi::{c_char, c_void};

pub const RMTDESK_CAP_DXGI: i32 = 1;
pub const RMTDESK_CAP_SCREENCAPTURE: i32 = 3;

pub const RMTDESK_SHORTCUT_ESCAPE: u32 = 1;
pub const RMTDESK_SHORTCUT_ALT_TAB: u32 = 2;
pub const RMTDESK_SHORTCUT_WIN_D: u32 = 3;
pub const RMTDESK_SHORTCUT_CTRL_SHIFT_ESC: u32 = 4;
pub const RMTDESK_SHORTCUT_LOCK_SCREEN: u32 = 5;
pub const RMTDESK_SHORTCUT_FILE_EXPLORER: u32 = 6;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RmtdeskMonitorInfo {
    pub index: u32,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: i32,
    pub name: [c_char; 64],
}

#[repr(C)]
pub struct RmtdeskCapturer {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RmtdeskH264Encoder {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RmtdeskH264Decoder {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RmtdeskAudioCapturer {
    _private: [u8; 0],
}

#[repr(C)]
pub struct RmtdeskAudioPlayer {
    _private: [u8; 0],
}

pub const RMTDESK_TRAY_EVENT_SHOW: i32 = 1;
pub const RMTDESK_TRAY_EVENT_COPY_ID: i32 = 2;
pub const RMTDESK_TRAY_EVENT_QUIT: i32 = 3;

#[repr(C)]
pub struct RmtdeskTray {
    _private: [u8; 0],
}

pub type RmtdeskTrayCallback = extern "C" fn(event_id: i32, user_data: *mut c_void);
pub type RmtdeskDownloadProgressCb =
    extern "C" fn(downloaded: u64, total: u64, user_data: *mut c_void);

#[repr(C)]
pub struct RmtdeskInputState {
    _private: [u8; 0],
}

extern "C" {
    pub fn rmtdesk_enum_monitors(
        out_list: *mut RmtdeskMonitorInfo,
        max_count: u32,
        out_count: *mut u32,
    ) -> i32;
    pub fn rmtdesk_get_virtual_screen(
        left: *mut i32,
        top: *mut i32,
        width: *mut i32,
        height: *mut i32,
    );

    pub fn rmtdesk_capture_create(monitor_index: u32) -> *mut RmtdeskCapturer;
    pub fn rmtdesk_capture_destroy(cap: *mut RmtdeskCapturer);
    pub fn rmtdesk_capture_backend(cap: *const RmtdeskCapturer) -> i32;
    pub fn rmtdesk_capture_dimensions(
        cap: *const RmtdeskCapturer,
        width: *mut u32,
        height: *mut u32,
    );
    pub fn rmtdesk_capture_frame(
        cap: *mut RmtdeskCapturer,
        timeout_ms: u32,
        refresh_if_idle: i32,
        out_bgra: *mut *mut u8,
        out_width: *mut u32,
        out_height: *mut u32,
        out_stride: *mut u32,
    ) -> i32;

    pub fn rmtdesk_h264_encoder_create(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
    ) -> *mut RmtdeskH264Encoder;
    pub fn rmtdesk_h264_encoder_destroy(enc: *mut RmtdeskH264Encoder);
    pub fn rmtdesk_h264_encoder_is_hardware(enc: *const RmtdeskH264Encoder) -> i32;
    pub fn rmtdesk_h264_encoder_name(
        enc: *const RmtdeskH264Encoder,
        buf: *mut c_char,
        cap: u32,
    ) -> i32;
    pub fn rmtdesk_h264_encoder_set_bitrate(enc: *mut RmtdeskH264Encoder, bitrate_bps: u32) -> i32;
    pub fn rmtdesk_h264_encoder_encode_bgra(
        enc: *mut RmtdeskH264Encoder,
        bgra: *const u8,
        src_width: u32,
        src_height: u32,
        src_stride: u32,
        timestamp_100ns: i64,
        force_keyframe: i32,
        out_data: *mut *mut u8,
        out_len: *mut u32,
        out_is_keyframe: *mut i32,
    ) -> i32;

    pub fn rmtdesk_h264_decoder_create() -> *mut RmtdeskH264Decoder;
    pub fn rmtdesk_h264_decoder_destroy(dec: *mut RmtdeskH264Decoder);
    pub fn rmtdesk_h264_decoder_decode_rgba(
        dec: *mut RmtdeskH264Decoder,
        h264_data: *const u8,
        h264_len: u32,
        timestamp_100ns: i64,
        out_rgba: *mut *mut u8,
        out_width: *mut u32,
        out_height: *mut u32,
    ) -> i32;

    pub fn rmtdesk_input_create() -> *mut RmtdeskInputState;
    pub fn rmtdesk_input_destroy(st: *mut RmtdeskInputState);
    pub fn rmtdesk_input_set_enabled(st: *mut RmtdeskInputState, enabled: i32);
    pub fn rmtdesk_input_set_monitor_rect(
        st: *mut RmtdeskInputState,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
    );
    pub fn rmtdesk_input_release_all(st: *mut RmtdeskInputState);
    pub fn rmtdesk_input_mouse_move(st: *mut RmtdeskInputState, nx: f32, ny: f32) -> i32;
    pub fn rmtdesk_input_mouse_move_relative(st: *mut RmtdeskInputState, dx: i32, dy: i32) -> i32;
    pub fn rmtdesk_input_mouse_button(
        st: *mut RmtdeskInputState,
        button: u8,
        pressed: i32,
        nx: f32,
        ny: f32,
    ) -> i32;
    pub fn rmtdesk_input_mouse_wheel(
        st: *mut RmtdeskInputState,
        delta_x: i32,
        delta_y: i32,
        nx: f32,
        ny: f32,
    ) -> i32;
    pub fn rmtdesk_input_key(
        st: *mut RmtdeskInputState,
        vk: u16,
        extended: i32,
        pressed: i32,
    ) -> i32;
    pub fn rmtdesk_input_shortcut(st: *mut RmtdeskInputState, shortcut_id: u32) -> i32;

    pub fn rmtdesk_init_dpi_awareness();
    pub fn rmtdesk_single_instance_acquire(mutex_name: *const c_char) -> *mut c_void;
    pub fn rmtdesk_single_instance_release(handle: *mut c_void);
    pub fn rmtdesk_activate_existing_window(title_substring: *const c_char) -> i32;
    pub fn rmtdesk_window_set_visible(title_substring: *const c_char, visible: i32) -> i32;
    pub fn rmtdesk_window_post_close(title_substring: *const c_char) -> i32;
    pub fn rmtdesk_show_error_dialog(title_utf8: *const c_char, message_utf8: *const c_char);
    pub fn rmtdesk_pick_file_utf8(out_path: *mut c_char, cap: u32) -> i32;
    pub fn rmtdesk_pick_folder_utf8(
        initial_path: *const c_char,
        out_path: *mut c_char,
        cap: u32,
    ) -> i32;
    pub fn rmtdesk_open_folder(path_utf8: *const c_char) -> i32;
    pub fn rmtdesk_open_url(url_utf8: *const c_char) -> i32;
    pub fn rmtdesk_launch_msi_installer(msi_path_utf8: *const c_char) -> i32;
    pub fn rmtdesk_autostart_get() -> i32;
    pub fn rmtdesk_autostart_set(enable: i32) -> i32;
    pub fn rmtdesk_set_prevent_sleep(enable: i32) -> i32;

    pub fn rmtdesk_tray_create(
        icon_rgba: *const u8,
        icon_size: u32,
        tooltip_utf8: *const c_char,
        cb: RmtdeskTrayCallback,
        user_data: *mut c_void,
    ) -> *mut RmtdeskTray;
    pub fn rmtdesk_tray_set_tooltip(tray: *mut RmtdeskTray, tooltip_utf8: *const c_char);
    pub fn rmtdesk_tray_set_menu_labels(
        tray: *mut RmtdeskTray,
        open: *const c_char,
        copy_id: *const c_char,
        quit: *const c_char,
    );
    pub fn rmtdesk_tray_destroy(tray: *mut RmtdeskTray);

    pub fn rmtdesk_system_http_proxy(url_utf8: *const c_char, out_proxy: *mut *mut c_char) -> i32;
    pub fn rmtdesk_http_get_utf8(
        url_utf8: *const c_char,
        user_agent_utf8: *const c_char,
        use_system_proxy: i32,
        out_body: *mut *mut c_char,
        out_len: *mut u32,
    ) -> i32;
    pub fn rmtdesk_http_download_file(
        url_utf8: *const c_char,
        user_agent_utf8: *const c_char,
        use_system_proxy: i32,
        dest_path_utf8: *const c_char,
        progress_cb: Option<RmtdeskDownloadProgressCb>,
        user_data: *mut c_void,
    ) -> i32;
    pub fn rmtdesk_secret_protect(
        plain: *const u8,
        plain_len: u32,
        out_cipher: *mut *mut u8,
        out_len: *mut u32,
    ) -> i32;
    pub fn rmtdesk_secret_unprotect(
        cipher: *const u8,
        cipher_len: u32,
        out_plain: *mut *mut u8,
        out_len: *mut u32,
    ) -> i32;
    pub fn rmtdesk_audio_capture_create() -> *mut RmtdeskAudioCapturer;
    pub fn rmtdesk_audio_capture_destroy(cap: *mut RmtdeskAudioCapturer);
    pub fn rmtdesk_audio_capture_read(
        cap: *mut RmtdeskAudioCapturer,
        out_samples: *mut i16,
        max_frames: u32,
        out_frames: *mut u32,
    ) -> i32;

    pub fn rmtdesk_audio_player_create() -> *mut RmtdeskAudioPlayer;
    pub fn rmtdesk_audio_player_destroy(player: *mut RmtdeskAudioPlayer);
    pub fn rmtdesk_audio_player_write(
        player: *mut RmtdeskAudioPlayer,
        samples: *const i16,
        frame_count: u32,
        volume: f32,
    ) -> i32;

    pub fn rmtdesk_free(ptr: *mut c_void);
    pub fn rmtdesk_clipboard_sequence() -> u32;
    pub fn rmtdesk_clipboard_set_utf8(utf8_text: *const c_char) -> i32;
    pub fn rmtdesk_clipboard_get_utf8(out_utf8: *mut *mut c_char) -> i32;
    pub fn rmtdesk_get_computer_name_utf8(buf: *mut c_char, cap: u32) -> i32;
    pub fn rmtdesk_get_local_appdata_utf8(buf: *mut c_char, cap: u32) -> i32;
}
