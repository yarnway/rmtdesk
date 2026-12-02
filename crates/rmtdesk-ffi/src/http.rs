use std::ffi::{c_char, c_void, CString};
use std::path::Path;
use std::ptr;

use crate::{sys, FfiError};

pub fn http_get_text(url: &str, user_agent: &str) -> Result<String, FfiError> {
    let c_url = CString::new(url).map_err(|_| FfiError::InvalidArg)?;
    let c_ua = CString::new(user_agent).map_err(|_| FfiError::InvalidArg)?;
    let mut out_ptr: *mut c_char = ptr::null_mut();
    let mut out_len = 0u32;
    let rc = unsafe {
        sys::rmtdesk_http_get_utf8(c_url.as_ptr(), c_ua.as_ptr(), &mut out_ptr, &mut out_len)
    };
    FfiError::from_code(rc)?;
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
        let cb = unsafe { &mut *(user_data as *mut F) };
        cb(downloaded, total);
    }
}

pub fn http_download_file<F: FnMut(u64, u64)>(
    url: &str,
    user_agent: &str,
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
            c_dest.as_ptr(),
            Some(download_progress_trampoline::<F>),
            (&mut on_progress as *mut F).cast(),
        )
    };
    FfiError::from_code(rc)
}
