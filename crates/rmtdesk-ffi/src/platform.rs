use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

use rmtdesk_proto::session::{MonitorInfo, ALL_MONITORS_INDEX};

use crate::{sys, FfiError};

pub fn init_dpi_awareness() {
    unsafe { sys::rmtdesk_init_dpi_awareness() };
}

pub fn virtual_screen_rect() -> MonitorInfo {
    let (mut left, mut top, mut width, mut height) = (0i32, 0i32, 1920i32, 1080i32);
    unsafe { sys::rmtdesk_get_virtual_screen(&mut left, &mut top, &mut width, &mut height) };
    MonitorInfo {
        index: ALL_MONITORS_INDEX,
        name: "全部屏幕（全景联合视图）".to_string(),
        left,
        top,
        width: width.max(1) as u32,
        height: height.max(1) as u32,
        is_primary: false,
    }
}

pub fn activate_existing_window(title_substring: &str) -> bool {
    let Ok(cstr) = CString::new(title_substring) else {
        return false;
    };
    unsafe { sys::rmtdesk_activate_existing_window(cstr.as_ptr()) != 0 }
}

pub fn window_set_visible(title_substring: &str, visible: bool) -> bool {
    let Ok(cstr) = CString::new(title_substring) else {
        return false;
    };
    unsafe { sys::rmtdesk_window_set_visible(cstr.as_ptr(), if visible { 1 } else { 0 }) != 0 }
}

pub fn window_post_close(title_substring: &str) -> bool {
    let Ok(cstr) = CString::new(title_substring) else {
        return false;
    };
    unsafe { sys::rmtdesk_window_post_close(cstr.as_ptr()) != 0 }
}

pub fn open_url(url: &str) -> Result<(), FfiError> {
    let cstr = CString::new(url).map_err(|_| FfiError::InvalidArg)?;
    FfiError::from_code(unsafe { sys::rmtdesk_open_url(cstr.as_ptr()) })
}

pub fn launch_msi_installer(msi_path: &std::path::Path) -> Result<(), FfiError> {
    let s = msi_path.to_str().ok_or(FfiError::InvalidArg)?;
    let cstr = CString::new(s).map_err(|_| FfiError::InvalidArg)?;
    FfiError::from_code(unsafe { sys::rmtdesk_launch_msi_installer(cstr.as_ptr()) })
}

pub fn autostart_is_enabled() -> bool {
    unsafe { sys::rmtdesk_autostart_get() != 0 }
}

pub fn set_autostart(enable: bool) -> Result<(), FfiError> {
    FfiError::from_code(unsafe { sys::rmtdesk_autostart_set(if enable { 1 } else { 0 }) })
}

pub fn set_prevent_sleep(enable: bool) -> Result<(), FfiError> {
    FfiError::from_code(unsafe { sys::rmtdesk_set_prevent_sleep(if enable { 1 } else { 0 }) })
}

pub fn show_error_dialog(title: &str, message: &str) {
    let t = CString::new(title).unwrap_or_else(|_| CString::new("RMTDesk").unwrap());
    let m = CString::new(message).unwrap_or_else(|_| CString::new("Unexpected error").unwrap());
    unsafe { sys::rmtdesk_show_error_dialog(t.as_ptr(), m.as_ptr()) };
}

pub fn pick_file_to_send() -> Option<PathBuf> {
    let mut buf = [0 as c_char; 1024];
    let rc = unsafe { sys::rmtdesk_pick_file_utf8(buf.as_mut_ptr(), buf.len() as u32) };
    if rc == 0 {
        let s = unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    None
}

pub fn pick_receive_folder(initial: &Path) -> Result<Option<PathBuf>, FfiError> {
    let initial = CString::new(initial.to_str().ok_or(FfiError::InvalidArg)?)
        .map_err(|_| FfiError::InvalidArg)?;
    let mut buffer = vec![0 as c_char; 4 * 32_768];
    let result = unsafe {
        sys::rmtdesk_pick_folder_utf8(initial.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    };
    match FfiError::from_code(result) {
        Ok(()) => {
            let path = unsafe { CStr::from_ptr(buffer.as_ptr()) };
            Ok(Some(
                path.to_str().map_err(|_| FfiError::InvalidArg)?.into(),
            ))
        }
        Err(FfiError::NoFrame) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn open_folder(path: &Path) -> Result<(), FfiError> {
    let path = CString::new(path.to_str().ok_or(FfiError::InvalidArg)?)
        .map_err(|_| FfiError::InvalidArg)?;
    FfiError::from_code(unsafe { sys::rmtdesk_open_folder(path.as_ptr()) })
}

pub fn enum_monitors() -> Vec<MonitorInfo> {
    let mut raw = [sys::RmtdeskMonitorInfo {
        index: 0,
        left: 0,
        top: 0,
        width: 0,
        height: 0,
        is_primary: 0,
        name: [0; 64],
    }; 16];
    let mut count = 0u32;
    let rc = unsafe { sys::rmtdesk_enum_monitors(raw.as_mut_ptr(), 16, &mut count) };
    if rc != 0 {
        return Vec::new();
    }
    let valid_count = (count as usize).min(raw.len());
    raw[..valid_count]
        .iter()
        .map(|m| {
            let name = unsafe { CStr::from_ptr(m.name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            MonitorInfo {
                index: m.index,
                name,
                left: m.left,
                top: m.top,
                width: m.width,
                height: m.height,
                is_primary: m.is_primary != 0,
            }
        })
        .collect()
}

pub struct SingleInstanceGuard {
    handle: *mut c_void,
}

unsafe impl Send for SingleInstanceGuard {}

impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> Option<Self> {
        let cname = CString::new(name).ok()?;
        let handle = unsafe { sys::rmtdesk_single_instance_acquire(cname.as_ptr()) };
        if handle.is_null() {
            None
        } else {
            Some(Self { handle })
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_single_instance_release(self.handle) };
    }
}

pub fn secret_protect(plain: &[u8]) -> Result<Vec<u8>, FfiError> {
    let plain_len = u32::try_from(plain.len()).map_err(|_| FfiError::InvalidArg)?;
    let mut ptr_out: *mut u8 = ptr::null_mut();
    let mut out_len = 0u32;
    let rc = unsafe {
        sys::rmtdesk_secret_protect(
            plain.as_ptr(),
            plain_len,
            &mut ptr_out,
            &mut out_len,
        )
    };
    FfiError::from_code(rc)?;
    if out_len == 0 {
        if !ptr_out.is_null() {
            unsafe { sys::rmtdesk_free(ptr_out.cast()) };
        }
        return Ok(Vec::new());
    }
    if ptr_out.is_null() {
        return Err(FfiError::Platform(-5));
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr_out, out_len as usize) };
    let vec = slice.to_vec();
    unsafe { sys::rmtdesk_free(ptr_out.cast()) };
    Ok(vec)
}

pub fn secret_unprotect(cipher: &[u8]) -> Result<Vec<u8>, FfiError> {
    let cipher_len = u32::try_from(cipher.len()).map_err(|_| FfiError::InvalidArg)?;
    let mut ptr_out: *mut u8 = ptr::null_mut();
    let mut out_len = 0u32;
    let rc = unsafe {
        sys::rmtdesk_secret_unprotect(
            cipher.as_ptr(),
            cipher_len,
            &mut ptr_out,
            &mut out_len,
        )
    };
    FfiError::from_code(rc)?;
    if out_len == 0 {
        if !ptr_out.is_null() {
            unsafe { sys::rmtdesk_free(ptr_out.cast()) };
        }
        return Ok(Vec::new());
    }
    if ptr_out.is_null() {
        return Err(FfiError::Platform(-5));
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr_out, out_len as usize) };
    let vec = slice.to_vec();
    unsafe {
        std::ptr::write_bytes(ptr_out, 0, out_len as usize);
        sys::rmtdesk_free(ptr_out.cast());
    }
    Ok(vec)
}

pub fn clipboard_sequence() -> u32 {
    unsafe { sys::rmtdesk_clipboard_sequence() }
}

pub fn clipboard_set_text(text: &str) -> Result<(), FfiError> {
    let cstr = CString::new(text).map_err(|_| FfiError::InvalidArg)?;
    FfiError::from_code(unsafe { sys::rmtdesk_clipboard_set_utf8(cstr.as_ptr()) })
}

pub fn clipboard_get_text() -> Result<String, FfiError> {
    let mut out: *mut c_char = ptr::null_mut();
    FfiError::from_code(unsafe { sys::rmtdesk_clipboard_get_utf8(&mut out) })?;
    if out.is_null() {
        return Ok(String::new());
    }
    let s = unsafe { CStr::from_ptr(out) }
        .to_string_lossy()
        .into_owned();
    unsafe { sys::rmtdesk_free(out.cast()) };
    Ok(s)
}

pub fn computer_name() -> String {
    let mut buf = [0 as c_char; 256];
    let rc = unsafe { sys::rmtdesk_get_computer_name_utf8(buf.as_mut_ptr(), buf.len() as u32) };
    if rc == 0 {
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    } else {
        "Windows-PC".to_string()
    }
}

pub fn local_appdata_dir() -> Option<PathBuf> {
    let mut buf = [0 as c_char; 512];
    let rc = unsafe { sys::rmtdesk_get_local_appdata_utf8(buf.as_mut_ptr(), buf.len() as u32) };
    if rc == 0 {
        let s = unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        Some(PathBuf::from(s))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::DesktopCapturer;

    #[test]
    fn secret_keystore_roundtrip() {
        let secret = b"rmtdesk-ed25519-secret-key-32byte";
        let protected = secret_protect(secret).expect("secret protect");
        assert_ne!(protected.as_slice(), secret);
        let recovered = secret_unprotect(&protected).expect("secret unprotect");
        assert_eq!(recovered.as_slice(), secret);
    }

    #[test]
    fn monitors_and_capture_work() {
        init_dpi_awareness();
        let mons = enum_monitors();
        assert!(!mons.is_empty(), "should detect at least one monitor");
        let vrect = virtual_screen_rect();
        assert!(vrect.width > 0 && vrect.height > 0);
        let cap_all =
            DesktopCapturer::new(ALL_MONITORS_INDEX).expect("create all-monitors capturer");
        let (aw, ah) = cap_all.dimensions();
        assert!(aw > 0 && ah > 0);
        let mut cap = DesktopCapturer::new(0).expect("create capturer");
        let (w, h) = cap.dimensions();
        assert!(w > 0 && h > 0);
        match cap.capture_frame(200) {
            Ok(frame) => {
                assert!(frame.width > 0 && frame.height > 0);
                assert_eq!(frame.bgra.len(), (frame.stride * frame.height) as usize);
            }
            // Isolated/non-active Windows desktops (e.g. headless CI/sandbox) cannot read the interactive screen surface.
            Err(FfiError::Platform(_)) | Err(FfiError::AccessLost) | Err(FfiError::NoFrame) => {}
            Err(other) => panic!("unexpected capture error: {other}"),
        }
    }
}
