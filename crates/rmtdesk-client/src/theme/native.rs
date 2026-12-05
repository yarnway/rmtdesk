use std::{ffi::c_void, mem::size_of, ptr};

use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::Palette;

const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;
const DWMWA_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
const SPI_GETHIGHCONTRAST: u32 = 0x0042;
const HCF_HIGHCONTRASTON: u32 = 0x0000_0001;

#[repr(C)]
struct HighContrast {
    size: u32,
    flags: u32,
    scheme: *mut u16,
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const c_void, size: u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn SystemParametersInfoW(action: u32, parameter: u32, value: *mut c_void, flags: u32) -> i32;
}

#[derive(Default)]
pub(crate) struct NativeCaption {
    applied: Option<(isize, bool, bool)>,
}

impl NativeCaption {
    pub fn sync(&mut self, frame: &eframe::Frame, palette: Palette, focused: bool) {
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get();
        let revision = (hwnd, palette.dark, focused);
        if self.applied == Some(revision) {
            return;
        }

        let (background, text) = if high_contrast() {
            (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
        } else {
            (color_ref(palette.rail_bg), color_ref(palette.text_primary))
        };

        // Windows versions without caption colors keep the OS-provided frame.
        let size = size_of::<u32>() as u32;
        unsafe {
            if DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&background as *const u32).cast(),
                size,
            ) >= 0
            {
                DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, (&text as *const u32).cast(), size);
            }
        }
        self.applied = Some(revision);
    }
}

fn high_contrast() -> bool {
    let size = size_of::<HighContrast>() as u32;
    let mut settings = HighContrast {
        size,
        flags: 0,
        scheme: ptr::null_mut(),
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            (&mut settings as *mut HighContrast).cast(),
            0,
        )
    };
    ok != 0 && settings.flags & HCF_HIGHCONTRASTON != 0
}

fn color_ref(color: Color32) -> u32 {
    u32::from_le_bytes([color.r(), color.g(), color.b(), 0])
}
