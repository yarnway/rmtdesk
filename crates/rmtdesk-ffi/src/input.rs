use rmtdesk_proto::session::{InputEvent, MonitorInfo, ShortcutKind};

use crate::{sys, FfiError};

pub struct InputInjector {
    raw: *mut sys::RmtdeskInputState,
}

unsafe impl Send for InputInjector {}

impl InputInjector {
    pub fn new() -> Result<Self, FfiError> {
        let raw = unsafe { sys::rmtdesk_input_create() };
        if raw.is_null() {
            return Err(FfiError::OutOfMemory);
        }
        Ok(Self { raw })
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        unsafe { sys::rmtdesk_input_set_enabled(self.raw, if enabled { 1 } else { 0 }) };
    }

    pub fn set_monitor(&mut self, mon: &MonitorInfo) {
        unsafe {
            sys::rmtdesk_input_set_monitor_rect(
                self.raw,
                mon.left,
                mon.top,
                mon.width,
                mon.height,
            );
        }
    }

    pub fn release_all(&mut self) {
        unsafe { sys::rmtdesk_input_release_all(self.raw) };
    }

    pub fn apply(&mut self, event: &InputEvent) -> Result<(), FfiError> {
        let rc = unsafe {
            match *event {
                InputEvent::MouseMove { nx, ny } => sys::rmtdesk_input_mouse_move(self.raw, nx, ny),
                InputEvent::MouseMoveRelative { dx, dy } => {
                    sys::rmtdesk_input_mouse_move_relative(self.raw, dx, dy)
                }
                InputEvent::MouseButton {
                    button,
                    pressed,
                    nx,
                    ny,
                } => sys::rmtdesk_input_mouse_button(
                    self.raw,
                    button,
                    if pressed { 1 } else { 0 },
                    nx,
                    ny,
                ),
                InputEvent::MouseWheel {
                    delta_x,
                    delta_y,
                    nx,
                    ny,
                } => sys::rmtdesk_input_mouse_wheel(self.raw, delta_x, delta_y, nx, ny),
                InputEvent::Key {
                    vk,
                    extended,
                    pressed,
                } => sys::rmtdesk_input_key(
                    self.raw,
                    vk,
                    if extended { 1 } else { 0 },
                    if pressed { 1 } else { 0 },
                ),
                InputEvent::Shortcut(kind) => {
                    let id = match kind {
                        ShortcutKind::Escape => sys::RMTDESK_SHORTCUT_ESCAPE,
                        ShortcutKind::AltTab => sys::RMTDESK_SHORTCUT_ALT_TAB,
                        ShortcutKind::WinD => sys::RMTDESK_SHORTCUT_WIN_D,
                        ShortcutKind::CtrlShiftEsc => sys::RMTDESK_SHORTCUT_CTRL_SHIFT_ESC,
                        ShortcutKind::LockScreen => sys::RMTDESK_SHORTCUT_LOCK_SCREEN,
                        ShortcutKind::FileExplorer => sys::RMTDESK_SHORTCUT_FILE_EXPLORER,
                    };
                    sys::rmtdesk_input_shortcut(self.raw, id)
                }
                InputEvent::ReleaseAll => {
                    sys::rmtdesk_input_release_all(self.raw);
                    0
                }
            }
        };
        FfiError::from_code(rc)
    }
}

impl Drop for InputInjector {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_input_destroy(self.raw) };
    }
}
