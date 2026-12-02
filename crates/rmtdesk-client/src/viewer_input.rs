use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect};
use rmtdesk_proto::session::{map_cross_os_vk, InputEvent, MouseMode};
use rmtdesk_proto::signaling::OsKind;

use crate::config::MacKeyMapping;

pub struct ViewerInputTracker {
    pub captured_focus: bool,
    pub mouse_mode: MouseMode,
    pub mac_key_mapping: MacKeyMapping,
    pub pass_system_shortcuts: bool,
    last_norm_pos: Option<(f32, f32)>,
    last_pointer_pos: Option<Pos2>,
    prev_modifiers: Modifiers,
}

impl Default for ViewerInputTracker {
    fn default() -> Self {
        Self {
            captured_focus: false,
            mouse_mode: MouseMode::Absolute,
            mac_key_mapping: MacKeyMapping::SwapCtrlCmd,
            pass_system_shortcuts: true,
            last_norm_pos: None,
            last_pointer_pos: None,
            prev_modifiers: Modifiers::NONE,
        }
    }
}

impl ViewerInputTracker {
    pub fn release_focus(&mut self) -> Option<InputEvent> {
        if self.captured_focus {
            self.captured_focus = false;
            self.last_pointer_pos = None;
            self.prev_modifiers = Modifiers::NONE;
            Some(InputEvent::ReleaseAll)
        } else {
            None
        }
    }

    /// Collects normalized mouse, wheel, and keyboard input events inside `video_rect`.
    pub fn collect_events(
        &mut self,
        ctx: &egui::Context,
        video_rect: Rect,
        allow_control: bool,
        remote_os: OsKind,
        is_hovered: bool,
    ) -> Vec<InputEvent> {
        let mut out = Vec::new();
        if !allow_control {
            if let Some(rel) = self.release_focus() {
                out.push(rel);
            }
            return out;
        }

        // Release all remote keys immediately if OS window loses focus!
        let window_focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if !window_focused {
            if let Some(rel) = self.release_focus() {
                out.push(rel);
            }
            return out;
        }

        let local_os = OsKind::current();
        let mut latest_move: Option<InputEvent> = None;

        ctx.input(|input| {
            // Track pointer click inside video rect to acquire focus
            if let Some(pos) = input.pointer.interact_pos() {
                if video_rect.contains(pos) && input.pointer.any_pressed() && is_hovered {
                    self.captured_focus = true;
                }
            }

            if !self.captured_focus {
                return;
            }

            // Modifier edge detection (Shift, Ctrl, Alt, Command/Win)
            let mods = input.modifiers;
            let mod_pairs = [
                (self.prev_modifiers.shift, mods.shift, 0xA0u16, false),
                (self.prev_modifiers.ctrl, mods.ctrl, 0xA2u16, false),
                (self.prev_modifiers.alt, mods.alt, 0xA4u16, false),
                (self.prev_modifiers.command && !mods.ctrl, mods.command && !mods.ctrl, 0x5Bu16, true),
            ];
            for (was, now, raw_vk, ext) in mod_pairs {
                if was != now {
                    if !self.pass_system_shortcuts && (raw_vk == 0x5B || raw_vk == 0x5C) {
                        continue;
                    }
                    let swap = self.mac_key_mapping == MacKeyMapping::SwapCtrlCmd;
                    let vk = map_cross_os_vk(raw_vk, local_os, remote_os, swap);
                    out.push(InputEvent::Key {
                        vk,
                        extended: ext || vk == 0x5B || vk == 0x5C,
                        pressed: now,
                    });
                }
            }
            self.prev_modifiers = mods;

            for ev in &input.events {
                match *ev {
                    Event::PointerMoved(pos) => {
                        if self.mouse_mode == MouseMode::Relative {
                            if let Some(prev) = self.last_pointer_pos {
                                let dx = (pos.x - prev.x).round() as i32;
                                let dy = (pos.y - prev.y).round() as i32;
                                if dx != 0 || dy != 0 {
                                    latest_move = Some(InputEvent::MouseMoveRelative { dx, dy });
                                }
                            }
                            self.last_pointer_pos = Some(pos);
                        } else if let Some((nx, ny)) = normalize_pos(pos, video_rect) {
                            let moved = self
                                .last_norm_pos
                                .map(|(lx, ly)| (lx - nx).abs() > 0.0002 || (ly - ny).abs() > 0.0002)
                                .unwrap_or(true);
                            if moved {
                                self.last_norm_pos = Some((nx, ny));
                                latest_move = Some(InputEvent::MouseMove { nx, ny });
                            }
                        }
                    }
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } => {
                        if pressed && !video_rect.contains(pos) {
                            continue;
                        }
                        if let Some((nx, ny)) = normalize_pos(pos, video_rect).or(self.last_norm_pos) {
                            self.last_norm_pos = Some((nx, ny));
                            let btn_id = match button {
                                PointerButton::Primary => 0,
                                PointerButton::Middle => 1,
                                PointerButton::Secondary => 2,
                                PointerButton::Extra1 => 3,
                                PointerButton::Extra2 => 4,
                            };
                            out.push(InputEvent::MouseButton {
                                button: btn_id,
                                pressed,
                                nx,
                                ny,
                            });
                        }
                    }
                    Event::MouseWheel { delta, .. } => {
                        if let Some((nx, ny)) = self.last_norm_pos {
                            let dx = (delta.x * 4.0).round().clamp(-1200.0, 1200.0) as i32;
                            let dy = (delta.y * 4.0).round().clamp(-1200.0, 1200.0) as i32;
                            if dx != 0 || dy != 0 {
                                out.push(InputEvent::MouseWheel {
                                    delta_x: dx,
                                    delta_y: dy,
                                    nx,
                                    ny,
                                });
                            }
                        }
                    }
                    Event::Key { key, pressed, .. } => {
                        if key == Key::Escape && pressed {
                            // Local Escape releases remote input focus safely!
                            self.captured_focus = false;
                            self.last_pointer_pos = None;
                            self.prev_modifiers = Modifiers::NONE;
                            out.push(InputEvent::ReleaseAll);
                            return;
                        }
                        if !self.pass_system_shortcuts
                            && mods.alt
                            && matches!(key, Key::Tab | Key::F4)
                        {
                            continue;
                        }
                        if let Some((raw_vk, ext)) = egui_key_to_vk(key) {
                            let swap = self.mac_key_mapping == MacKeyMapping::SwapCtrlCmd;
                            let vk = map_cross_os_vk(raw_vk, local_os, remote_os, swap);
                            out.push(InputEvent::Key {
                                vk,
                                extended: ext,
                                pressed,
                            });
                        }
                    }
                    _ => {}
                }
            }
        });

        // Coalesce pointer movement so we send at most 1 move per render frame
        if let Some(mv) = latest_move {
            out.insert(0, mv);
        }

        out
    }
}

fn normalize_pos(pos: Pos2, rect: Rect) -> Option<(f32, f32)> {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return None;
    }
    let nx = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let ny = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
    Some((nx, ny))
}

fn egui_key_to_vk(key: Key) -> Option<(u16, bool)> {
    Some(match key {
        Key::ArrowDown => (0x28, true),
        Key::ArrowLeft => (0x25, true),
        Key::ArrowRight => (0x27, true),
        Key::ArrowUp => (0x26, true),
        Key::Escape => (0x1B, false),
        Key::Tab => (0x09, false),
        Key::Backspace => (0x08, false),
        Key::Enter => (0x0D, false),
        Key::Space => (0x20, false),
        Key::Insert => (0x2D, true),
        Key::Delete => (0x2E, true),
        Key::Home => (0x24, true),
        Key::End => (0x23, true),
        Key::PageUp => (0x21, true),
        Key::PageDown => (0x22, true),
        Key::Minus => (0xBD, false),
        Key::Plus | Key::Equals => (0xBB, false),
        Key::Comma => (0xBC, false),
        Key::Period => (0xBE, false),
        Key::Slash => (0xBF, false),
        Key::Backslash => (0xDC, false),
        Key::Semicolon | Key::Colon => (0xBA, false),
        Key::Quote => (0xDE, false),
        Key::Backtick => (0xC0, false),
        Key::OpenBracket => (0xDB, false),
        Key::CloseBracket => (0xDD, false),
        Key::Num0 => (b'0' as u16, false),
        Key::Num1 => (b'1' as u16, false),
        Key::Num2 => (b'2' as u16, false),
        Key::Num3 => (b'3' as u16, false),
        Key::Num4 => (b'4' as u16, false),
        Key::Num5 => (b'5' as u16, false),
        Key::Num6 => (b'6' as u16, false),
        Key::Num7 => (b'7' as u16, false),
        Key::Num8 => (b'8' as u16, false),
        Key::Num9 => (b'9' as u16, false),
        Key::A => (b'A' as u16, false),
        Key::B => (b'B' as u16, false),
        Key::C => (b'C' as u16, false),
        Key::D => (b'D' as u16, false),
        Key::E => (b'E' as u16, false),
        Key::F => (b'F' as u16, false),
        Key::G => (b'G' as u16, false),
        Key::H => (b'H' as u16, false),
        Key::I => (b'I' as u16, false),
        Key::J => (b'J' as u16, false),
        Key::K => (b'K' as u16, false),
        Key::L => (b'L' as u16, false),
        Key::M => (b'M' as u16, false),
        Key::N => (b'N' as u16, false),
        Key::O => (b'O' as u16, false),
        Key::P => (b'P' as u16, false),
        Key::Q => (b'Q' as u16, false),
        Key::R => (b'R' as u16, false),
        Key::S => (b'S' as u16, false),
        Key::T => (b'T' as u16, false),
        Key::U => (b'U' as u16, false),
        Key::V => (b'V' as u16, false),
        Key::W => (b'W' as u16, false),
        Key::X => (b'X' as u16, false),
        Key::Y => (b'Y' as u16, false),
        Key::Z => (b'Z' as u16, false),
        Key::F1 => (0x70, false),
        Key::F2 => (0x71, false),
        Key::F3 => (0x72, false),
        Key::F4 => (0x73, false),
        Key::F5 => (0x74, false),
        Key::F6 => (0x75, false),
        Key::F7 => (0x76, false),
        Key::F8 => (0x77, false),
        Key::F9 => (0x78, false),
        Key::F10 => (0x79, false),
        Key::F11 => (0x7A, false),
        Key::F12 => (0x7B, false),
        _ => return None,
    })
}
