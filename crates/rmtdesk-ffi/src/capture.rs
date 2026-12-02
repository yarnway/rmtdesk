use std::ptr;

use crate::{sys, FfiError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackend {
    Dxgi,
    Gdi,
    ScreenCaptureKit,
}

pub struct CapturedFrame<'a> {
    pub bgra: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

pub struct DesktopCapturer {
    raw: *mut sys::RmtdeskCapturer,
}

// DesktopCapturer is exclusively owned and moved onto the dedicated capture thread.
unsafe impl Send for DesktopCapturer {}

impl DesktopCapturer {
    pub fn new(monitor_index: u32) -> Result<Self, FfiError> {
        let raw = unsafe { sys::rmtdesk_capture_create(monitor_index) };
        if raw.is_null() {
            return Err(FfiError::Platform(-5));
        }
        Ok(Self { raw })
    }

    pub fn backend(&self) -> CaptureBackend {
        match unsafe { sys::rmtdesk_capture_backend(self.raw) } {
            sys::RMTDESK_CAP_DXGI => CaptureBackend::Dxgi,
            sys::RMTDESK_CAP_SCREENCAPTURE => CaptureBackend::ScreenCaptureKit,
            _ => CaptureBackend::Gdi,
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        let mut w = 0;
        let mut h = 0;
        unsafe { sys::rmtdesk_capture_dimensions(self.raw, &mut w, &mut h) };
        (w, h)
    }

    pub fn capture_frame(&mut self, timeout_ms: u32) -> Result<CapturedFrame<'_>, FfiError> {
        let mut ptr_bgra: *mut u8 = ptr::null_mut();
        let mut width = 0u32;
        let mut height = 0u32;
        let mut stride = 0u32;
        let rc = unsafe {
            sys::rmtdesk_capture_frame(
                self.raw,
                timeout_ms,
                &mut ptr_bgra,
                &mut width,
                &mut height,
                &mut stride,
            )
        };
        FfiError::from_code(rc)?;
        let len = (stride as usize).saturating_mul(height as usize);
        let bgra = unsafe { std::slice::from_raw_parts(ptr_bgra, len) };
        Ok(CapturedFrame {
            bgra,
            width,
            height,
            stride,
        })
    }
}

impl Drop for DesktopCapturer {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_capture_destroy(self.raw) };
    }
}
