use std::ffi::{c_void, CString};

use crate::sys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    ShowMainWindow,
    CopyDeviceId,
    QuitApp,
}

type BoxedTrayHandler = Box<dyn Fn(TrayEvent) + Send + Sync + 'static>;

extern "C" fn tray_trampoline(event_id: i32, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let handler = unsafe { &*(user_data as *const BoxedTrayHandler) };
        let ev = match event_id {
            sys::RMTDESK_TRAY_EVENT_SHOW => TrayEvent::ShowMainWindow,
            sys::RMTDESK_TRAY_EVENT_COPY_ID => TrayEvent::CopyDeviceId,
            sys::RMTDESK_TRAY_EVENT_QUIT => TrayEvent::QuitApp,
            _ => return,
        };
        handler(ev);
    }));
}

pub struct SystemTray {
    raw: *mut sys::RmtdeskTray,
    handler_ptr: *mut BoxedTrayHandler,
}

unsafe impl Send for SystemTray {}

impl SystemTray {
    pub fn new<F>(icon_rgba: &[u8], icon_size: u32, tooltip: &str, on_event: F) -> Option<Self>
    where
        F: Fn(TrayEvent) + Send + Sync + 'static,
    {
        if icon_size == 0 || icon_size > 256 {
            return None;
        }
        let needed = (icon_size as usize)
            .checked_mul(icon_size as usize)?
            .checked_mul(4)?;
        if icon_rgba.len() < needed {
            return None;
        }
        let c_tip = CString::new(tooltip).ok()?;
        let boxed: Box<BoxedTrayHandler> = Box::new(Box::new(on_event));
        let handler_ptr = Box::into_raw(boxed);

        let raw = unsafe {
            sys::rmtdesk_tray_create(
                icon_rgba.as_ptr(),
                icon_size,
                c_tip.as_ptr(),
                tray_trampoline,
                handler_ptr.cast(),
            )
        };
        if raw.is_null() {
            unsafe {
                drop(Box::from_raw(handler_ptr));
            }
            return None;
        }
        Some(Self { raw, handler_ptr })
    }

    pub fn set_tooltip(&self, tooltip: &str) {
        if let Ok(c_tip) = CString::new(tooltip) {
            unsafe { sys::rmtdesk_tray_set_tooltip(self.raw, c_tip.as_ptr()) };
        }
    }

    pub fn set_menu_labels(&self, open: &str, copy_id: &str, quit: &str) {
        if let (Ok(open), Ok(copy_id), Ok(quit)) =
            (CString::new(open), CString::new(copy_id), CString::new(quit))
        {
            unsafe {
                sys::rmtdesk_tray_set_menu_labels(
                    self.raw,
                    open.as_ptr(),
                    copy_id.as_ptr(),
                    quit.as_ptr(),
                );
            }
        }
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        // Destroy native tray thread FIRST before freeing callback closure!
        unsafe {
            sys::rmtdesk_tray_destroy(self.raw);
            drop(Box::from_raw(self.handler_ptr));
        }
    }
}
