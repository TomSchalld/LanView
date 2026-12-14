//! Injects viewer input into macOS via CGEvent. Needs the Accessibility
//! permission; without it CGEventPost silently does nothing.
#![allow(deprecated)]

use crate::protocol::InputEvent;
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_core_graphics::*;
use std::collections::HashSet;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

pub fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub struct Injector {
    source: objc2_core_foundation::CFRetained<CGEventSource>,
    bounds: CGRect,
    pos: CGPoint,
    buttons: HashSet<u8>,
    keys: HashSet<u16>,
}
// CF event objects are thread-safe to create/post; the injector is only used from one task.
unsafe impl Send for Injector {}

fn modifier_flag(vk: u16) -> Option<CGEventFlags> {
    Some(match vk {
        54 | 55 => CGEventFlags::MaskCommand,
        56 | 60 => CGEventFlags::MaskShift,
        58 | 61 => CGEventFlags::MaskAlternate,
        59 | 62 => CGEventFlags::MaskControl,
        _ => return None,
    })
}

impl Injector {
    pub fn new() -> Option<Self> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)?;
        let bounds = CGDisplayBounds(CGMainDisplayID());
        Some(Self { source, bounds, pos: bounds.origin, buttons: HashSet::new(), keys: HashSet::new() })
    }

    fn flags(&self) -> CGEventFlags {
        self.keys.iter().filter_map(|k| modifier_flag(*k)).fold(CGEventFlags(0), |a, f| a | f)
    }

    fn point(&self, x: f64, y: f64) -> CGPoint {
        // Stay one point inside the edge so the cursor never lands on a neighbouring display.
        let px = (self.bounds.size.width - 1.0).max(0.0);
        let py = (self.bounds.size.height - 1.0).max(0.0);
        CGPoint { x: self.bounds.origin.x + x * px, y: self.bounds.origin.y + y * py }
    }

    fn post(&self, ev: Option<objc2_core_foundation::CFRetained<CGEvent>>) {
        if let Some(ev) = ev {
            CGEvent::set_flags(Some(&ev), self.flags());
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&ev));
        }
    }

    fn mouse(&mut self, ty: CGEventType, button: u8, clicks: i64) {
        let b = match button { 0 => CGMouseButton::Left, 1 => CGMouseButton::Right, _ => CGMouseButton::Center };
        let ev = CGEvent::new_mouse_event(Some(&self.source), ty, self.pos, b);
        if let Some(e) = &ev {
            CGEvent::set_integer_value_field(Some(e), CGEventField::MouseEventClickState, clicks);
            if button > 1 {
                CGEvent::set_integer_value_field(Some(e), CGEventField::MouseEventButtonNumber, button as i64);
            }
        }
        self.post(ev);
    }

    pub fn handle(&mut self, e: InputEvent) {
        match e {
            InputEvent::Move { x, y } => {
                self.pos = self.point(x, y);
                let ty = if self.buttons.contains(&0) { CGEventType::LeftMouseDragged }
                    else if self.buttons.contains(&1) { CGEventType::RightMouseDragged }
                    else if !self.buttons.is_empty() { CGEventType::OtherMouseDragged }
                    else { CGEventType::MouseMoved };
                let button = if self.buttons.contains(&1) && !self.buttons.contains(&0) { 1 } else { 0 };
                self.mouse(ty, button, 0);
            }
            InputEvent::Button { button, down, clicks, x, y } => {
                self.pos = self.point(x, y);
                // Ignore repeats: a duplicate down/up would desync the held-button state.
                if down == self.buttons.contains(&button) { return; }
                let ty = match (button, down) {
                    (0, true) => CGEventType::LeftMouseDown, (0, false) => CGEventType::LeftMouseUp,
                    (1, true) => CGEventType::RightMouseDown, (1, false) => CGEventType::RightMouseUp,
                    (_, true) => CGEventType::OtherMouseDown, (_, false) => CGEventType::OtherMouseUp,
                };
                if down { self.buttons.insert(button); } else { self.buttons.remove(&button); }
                self.mouse(ty, button, clicks as i64);
            }
            InputEvent::Scroll { dx, dy } => {
                let ev = CGEvent::new_scroll_wheel_event2(Some(&self.source), CGScrollEventUnit::Pixel, 2, dy as i32, dx as i32, 0);
                self.post(ev);
            }
            InputEvent::Text(t) => {
                let u: Vec<u16> = t.encode_utf16().collect();
                for down in [true, false] {
                    let ev = CGEvent::new_keyboard_event(Some(&self.source), 0, down);
                    if let Some(e) = &ev {
                        unsafe { CGEvent::keyboard_set_unicode_string(Some(e), u.len() as _, u.as_ptr()) };
                    }
                    self.post(ev);
                }
            }
            InputEvent::Key { down, vk } => {
                if vk == 57 || vk > 0x7f { return; } // caps lock toggling not supported yet; vk range is 0..=0x7f
                if down { self.keys.insert(vk); } else { self.keys.remove(&vk); }
                let ev = CGEvent::new_keyboard_event(Some(&self.source), vk, down);
                self.post(ev);
            }
        }
    }

    /// Release anything still held so a dropped connection can't leave a stuck key or button.
    fn release_all(&mut self) {
        for k in std::mem::take(&mut self.keys) {
            self.post(CGEvent::new_keyboard_event(Some(&self.source), k, false));
        }
        for b in std::mem::take(&mut self.buttons) {
            let ty = match b { 0 => CGEventType::LeftMouseUp, 1 => CGEventType::RightMouseUp, _ => CGEventType::OtherMouseUp };
            self.mouse(ty, b, 1);
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) { self.release_all(); }
}
