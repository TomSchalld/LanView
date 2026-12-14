//! Text clipboard bridge over NSPasteboard (polled via `changeCount`; macOS has no change notification).

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

/// Larger payloads are not synced in either direction.
pub const MAX_BYTES: usize = 1 << 20;

pub struct Clipboard {
    pb: objc2::rc::Retained<NSPasteboard>,
    seen: isize,
}

// Only used from the single session task.
unsafe impl Send for Clipboard {}

impl Clipboard {
    /// Starts with the current contents marked as seen, so connecting never pushes old clipboard data.
    pub fn new() -> Self {
        let pb = NSPasteboard::generalPasteboard();
        let seen = pb.changeCount();
        Self { pb, seen }
    }

    /// Returns the new text if the host clipboard changed since the last call (and holds text).
    pub fn poll(&mut self) -> Option<String> {
        let n = self.pb.changeCount();
        if n == self.seen {
            return None;
        }
        self.seen = n;
        let s = self.pb.stringForType(unsafe { NSPasteboardTypeString })?.to_string();
        (!s.is_empty() && s.len() <= MAX_BYTES).then_some(s)
    }

    /// Replaces the host clipboard text without it being reported back by `poll`.
    pub fn set(&mut self, text: &str) {
        if text.len() > MAX_BYTES {
            return;
        }
        self.pb.clearContents();
        let ns = objc2_foundation::NSString::from_str(text);
        self.pb.setString_forType(&ns, unsafe { NSPasteboardTypeString });
        self.seen = self.pb.changeCount();
    }
}
