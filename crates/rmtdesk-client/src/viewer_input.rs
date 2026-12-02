use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};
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
    buttons_down: [bool; 5],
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
            buttons_down: [false; 5],
        }
    }
}

impl ViewerInputTracker {
    pub fn release_focus(&mut self) -> Option<InputEvent> {
        if self.captured_focus {
            self.captured_focus = false;
            self.last_pointer_pos = None;
            self.last_norm_pos = None;
            self.buttons_down = [false; 5];
            self.prev_modifiers = Modifiers::NONE;
            Some(InputEvent::ReleaseAll)
        } else {
            None
        }
    }

    /// Collects input in its original order, coalescing only adjacent pointer moves.
    pub fn collect_events(
        &mut self,
        ctx: &egui::Context,
        video_rect: Rect,
        allow_control: bool,
        remote_os: OsKind,
        is_hovered: bool,
        local_hotkeys: bool,
    ) -> Vec<InputEvent> {
        if !allow_control || !ctx.input(|i| i.focused && i.viewport().focused.unwrap_or(true)) {
            return self.release_focus().into_iter().collect();
        }

        let mut out = Vec::new();
        ctx.input(|input| {
            for event in &input.events {
                if let Event::PointerButton {
                    pos, pressed: true, ..
                } = event
                {
                    if video_rect.contains(*pos) && is_hovered {
                        self.captured_focus = true;
                    } else if let Some(release) = self.release_focus() {
                        out.push(release);
                    }
                }
                if !self.captured_focus {
                    continue;
                }

                let event_modifiers = match event {
                    Event::PointerButton { modifiers, .. }
                    | Event::MouseWheel { modifiers, .. }
                    | Event::Key { modifiers, .. } => Some(*modifiers),
                    _ => None,
                };
                if let Some(modifiers) = event_modifiers {
                    self.sync_modifiers(modifiers, remote_os, &mut out);
                }

                match *event {
                    Event::PointerMoved(pos) => {
                        let dragging = self.buttons_down.contains(&true);
                        if !dragging && (!video_rect.contains(pos) || !is_hovered) {
                            self.last_pointer_pos = None;
                            continue;
                        }
                        if self.mouse_mode == MouseMode::Relative {
                            if let Some(previous) = self.last_pointer_pos {
                                let dx = (pos.x - previous.x).round() as i32;
                                let dy = (pos.y - previous.y).round() as i32;
                                if dx != 0 || dy != 0 {
                                    push_input(&mut out, InputEvent::MouseMoveRelative { dx, dy });
                                }
                            }
                        } else if let Some((nx, ny)) = normalize_pos(pos, video_rect) {
                            if self.last_norm_pos != Some((nx, ny)) {
                                self.last_norm_pos = Some((nx, ny));
                                push_input(&mut out, InputEvent::MouseMove { nx, ny });
                            }
                        }
                        self.last_pointer_pos = Some(pos);
                    }
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } => {
                        let button = match button {
                            PointerButton::Primary => 0,
                            PointerButton::Middle => 1,
                            PointerButton::Secondary => 2,
                            PointerButton::Extra1 => 3,
                            PointerButton::Extra2 => 4,
                        };
                        if !pressed && !self.buttons_down[button] {
                            continue;
                        }
                        if let Some((nx, ny)) = normalize_pos(pos, video_rect) {
                            self.last_norm_pos = Some((nx, ny));
                            self.last_pointer_pos = Some(pos);
                            self.buttons_down[button] = pressed;
                            out.push(InputEvent::MouseButton {
                                button: button as u8,
                                pressed,
                                nx,
                                ny,
                            });
                        }
                    }
                    Event::MouseWheel { unit, delta, .. } if is_hovered => {
                        if let Some((nx, ny)) = self
                            .last_pointer_pos
                            .or(input.pointer.hover_pos())
                            .and_then(|pos| normalize_pos(pos, video_rect))
                        {
                            let (delta_x, delta_y) = wheel_delta(unit, delta);
                            if delta_x != 0 || delta_y != 0 {
                                out.push(InputEvent::MouseWheel {
                                    delta_x,
                                    delta_y,
                                    nx,
                                    ny,
                                });
                            }
                        }
                    }
                    Event::Key {
                        key,
                        pressed,
                        modifiers,
                        ..
                    } => {
                        if key == Key::Escape && pressed {
                            out.extend(self.release_focus());
                            return;
                        }
                        if (local_hotkeys
                            && (key == Key::F11
                                || (modifiers.ctrl
                                    && modifiers.alt
                                    && matches!(key, Key::V | Key::M | Key::D))))
                            || (!self.pass_system_shortcuts
                                && modifiers.alt
                                && matches!(key, Key::Tab | Key::F4))
                        {
                            continue;
                        }
                        if let Some((raw_vk, extended)) = egui_key_to_vk(key) {
                            let swap = self.mac_key_mapping == MacKeyMapping::SwapCtrlCmd;
                            let vk = map_cross_os_vk(raw_vk, OsKind::current(), remote_os, swap);
                            out.push(InputEvent::Key {
                                vk,
                                extended,
                                pressed,
                            });
                        }
                    }
                    _ => {}
                }
            }
            if self.captured_focus {
                self.sync_modifiers(input.modifiers, remote_os, &mut out);
            }
        });
        out
    }

    fn sync_modifiers(&mut self, mods: Modifiers, remote_os: OsKind, out: &mut Vec<InputEvent>) {
        let previous = self.prev_modifiers;
        self.prev_modifiers = mods;
        for (was, now, raw_vk) in [
            (previous.shift, mods.shift, 0xA0),
            (previous.ctrl, mods.ctrl, 0xA2),
            (previous.alt, mods.alt, 0xA4),
            (previous.mac_cmd, mods.mac_cmd, 0x5B),
        ] {
            if was != now && (self.pass_system_shortcuts || raw_vk != 0x5B) {
                let swap = self.mac_key_mapping == MacKeyMapping::SwapCtrlCmd;
                let vk = map_cross_os_vk(raw_vk, OsKind::current(), remote_os, swap);
                out.push(InputEvent::Key {
                    vk,
                    extended: matches!(vk, 0x5B | 0x5C),
                    pressed: now,
                });
            }
        }
    }
}

fn wheel_delta(unit: MouseWheelUnit, delta: egui::Vec2) -> (i32, i32) {
    let multiplier = match unit {
        MouseWheelUnit::Point => 4.0,
        MouseWheelUnit::Line => 120.0,
        MouseWheelUnit::Page => 360.0,
    };
    let ticks = |points: f32| (points * multiplier).round().clamp(-1200.0, 1200.0) as i32;
    (-ticks(delta.x), ticks(delta.y))
}

fn push_input(out: &mut Vec<InputEvent>, event: InputEvent) {
    match (out.last_mut(), &event) {
        (Some(last @ InputEvent::MouseMove { .. }), InputEvent::MouseMove { .. }) => *last = event,
        (
            Some(InputEvent::MouseMoveRelative { dx, dy }),
            InputEvent::MouseMoveRelative { dx: x, dy: y },
        ) => {
            *dx = dx.saturating_add(*x);
            *dy = dy.saturating_add(*y);
        }
        _ => out.push(event),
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, RawInput};

    #[test]
    fn dragging_preserves_button_and_motion_order() {
        let mut tracker = ViewerInputTracker::default();
        let context = egui::Context::default();
        let button = |pressed, x| Event::PointerButton {
            pos: pos2(x, 20.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let input = RawInput {
            events: vec![
                button(true, 10.0),
                Event::PointerMoved(pos2(30.0, 20.0)),
                Event::PointerMoved(pos2(55.0, 20.0)),
                button(false, 60.0),
                Event::PointerMoved(pos2(70.0, 20.0)),
            ],
            ..Default::default()
        };
        let _ = context.run(input, |ctx| {
            let events = tracker.collect_events(
                ctx,
                Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
                true,
                OsKind::Windows,
                true,
                false,
            );
            assert!(matches!(events.as_slice(), [
                InputEvent::MouseButton { pressed: true, .. },
                InputEvent::MouseMove { nx, .. },
                InputEvent::MouseButton { pressed: false, .. },
                InputEvent::MouseMove { nx: after, .. }
            ] if *nx == 0.55 && *after == 0.7));
        });
    }

    #[test]
    fn relative_moves_accumulate_and_line_wheel_uses_full_tick() {
        let mut events = Vec::new();
        push_input(&mut events, InputEvent::MouseMoveRelative { dx: 2, dy: 3 });
        push_input(&mut events, InputEvent::MouseMoveRelative { dx: 4, dy: -1 });
        assert!(matches!(
            events.as_slice(),
            [InputEvent::MouseMoveRelative { dx: 6, dy: 2 }]
        ));
        assert_eq!(
            wheel_delta(MouseWheelUnit::Line, vec2(-1.0, 1.0)),
            (120, 120)
        );
    }

    #[test]
    fn quick_keyboard_shortcut_keeps_its_per_event_modifier() {
        let mut tracker = ViewerInputTracker {
            captured_focus: true,
            ..Default::default()
        };
        let context = egui::Context::default();
        let key = |pressed| Event::Key {
            key: Key::C,
            physical_key: Some(Key::C),
            pressed,
            repeat: false,
            modifiers: Modifiers::CTRL,
        };
        let input = RawInput {
            events: vec![key(true), key(false)],
            ..Default::default()
        };
        let _ = context.run(input, |ctx| {
            let events = tracker.collect_events(
                ctx,
                Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
                true,
                OsKind::current(),
                true,
                false,
            );
            assert!(matches!(
                events.as_slice(),
                [
                    InputEvent::Key {
                        vk: 0xA2,
                        pressed: true,
                        ..
                    },
                    InputEvent::Key {
                        vk: 0x43,
                        pressed: true,
                        ..
                    },
                    InputEvent::Key {
                        vk: 0x43,
                        pressed: false,
                        ..
                    },
                    InputEvent::Key {
                        vk: 0xA2,
                        pressed: false,
                        ..
                    }
                ]
            ));
        });
    }
}
