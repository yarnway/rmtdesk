use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::ptr;

use crate::{sys, FfiError};

pub fn system_http_proxy(url: &str) -> Result<Option<String>, FfiError> {
    let url = CString::new(url).map_err(|_| FfiError::InvalidArg)?;
    let mut proxy = ptr::null_mut();
    FfiError::from_code(unsafe { sys::rmtdesk_system_http_proxy(url.as_ptr(), &mut proxy) })?;
    if proxy.is_null() {
        return Ok(None);
    }
    let endpoint = unsafe { CStr::from_ptr(proxy) }.to_string_lossy().into_owned();
    unsafe { sys::rmtdesk_free(proxy.cast()) };
    Ok(Some(endpoint))
}

pub fn http_get_text(url: &str, user_agent: &str, use_system_proxy: bool) -> Result<String, FfiError> {
    let c_url = CString::new(url).map_err(|_| FfiError::InvalidArg)?;
    let c_ua = CString::new(user_agent).map_err(|_| FfiError::InvalidArg)?;
    let mut out_ptr: *mut c_char = ptr::null_mut();
    let mut out_len = 0u32;
    let rc = unsafe {
        sys::rmtdesk_http_get_utf8(c_url.as_ptr(), c_ua.as_ptr(), i32::from(use_system_proxy), &mut out_ptr, &mut out_len)
    };
    FfiError::from_code(rc)?;
    if out_ptr.is_null() {
        return if out_len == 0 {
            Ok(String::new())
        } else {
            Err(FfiError::Platform(-5))
        };
    }
    let bytes = unsafe { std::slice::from_raw_parts(out_ptr as *const u8, out_len as usize) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    unsafe { sys::rmtdesk_free(out_ptr.cast()) };
    Ok(text)
}

extern "C" fn download_progress_trampoline<F: FnMut(u64, u64)>(
    downloaded: u64,
    total: u64,
    user_data: *mut c_void,
) {
    if !user_data.is_null() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let cb = unsafe { &mut *(user_data as *mut F) };
            cb(downloaded, total);
        }));
    }
}

pub fn http_download_file<F: FnMut(u64, u64)>(
    url: &str,
    user_agent: &str,
    use_system_proxy: bool,
    dest: &Path,
    mut on_progress: F,
) -> Result<(), FfiError> {
    let c_url = CString::new(url).map_err(|_| FfiError::InvalidArg)?;
    let c_ua = CString::new(user_agent).map_err(|_| FfiError::InvalidArg)?;
    let dest_str = dest.to_str().ok_or(FfiError::InvalidArg)?;
    let c_dest = CString::new(dest_str).map_err(|_| FfiError::InvalidArg)?;
    let rc = unsafe {
        sys::rmtdesk_http_download_file(
            c_url.as_ptr(),
            c_ua.as_ptr(),
            i32::from(use_system_proxy),
            c_dest.as_ptr(),
            Some(download_progress_trampoline::<F>),
            (&mut on_progress as *mut F).cast(),
        )
    };
    FfiError::from_code(rc)
}
