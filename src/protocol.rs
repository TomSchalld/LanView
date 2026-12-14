//! Wire protocol: every WS message is binary, first byte = type.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

pub const MSG_HELLO: u8 = 0x01;
pub const MSG_WELCOME: u8 = 0x02;
pub const MSG_ERROR: u8 = 0x7f;
pub const MSG_PING: u8 = 0x41;
/// JSON `{codec,width,height}`; sent before the first keyframe of a stream/config change.
pub const MSG_VIDEO_CONFIG: u8 = 0x10;
/// `[flags u8 (bit0 = keyframe)][pts_us u64 BE][Annex B access unit]`.
pub const MSG_VIDEO_FRAME: u8 = 0x11;
/// Viewer -> host: please send a keyframe.
/// Host -> viewer: JSON `{codec,sampleRate,channels,description}` (description = hex AudioSpecificConfig).
pub const MSG_AUDIO_CONFIG: u8 = 0x13;
/// Host -> viewer: `[pts_us u64][raw AAC packet]`.
pub const MSG_AUDIO_FRAME: u8 = 0x14;
pub const MSG_KEYFRAME_REQ: u8 = 0x12;

#[derive(Deserialize)]
pub struct Hello {
    pub version: u32,
    pub pin: Option<String>,
    pub token: Option<String>,
}

#[derive(Serialize)]
pub struct Welcome<'a> {
    pub version: u32,
    pub token: &'a str,
}

pub fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + payload.len());
    v.push(kind);
    v.extend_from_slice(payload);
    v
}

#[derive(Serialize)]
pub struct VideoConfig<'a> {
    pub codec: &'a str,
    pub width: usize,
    pub height: usize,
}

// ---- Input (viewer -> host), all integers big-endian -----------------------
/// `[x f32][y f32]`, normalized 0..1 over the captured display.
pub const MSG_MOUSE_MOVE: u8 = 0x20;
/// `[button u8 (CG numbering: 0 left, 1 right, 2 middle, 3+ other)][down u8][clicks u8][x f32][y f32]`.
pub const MSG_MOUSE_BUTTON: u8 = 0x21;
/// `[dx i16][dy i16]` in pixels, positive = up / left (CGEvent convention).
pub const MSG_SCROLL: u8 = 0x22;
/// `[down u8][mac virtual keycode u16]`.
pub const MSG_KEY: u8 = 0x23;
/// UTF-8 text typed verbatim on the host (on-screen keyboards), max 64 bytes.
pub const MSG_TEXT: u8 = 0x24;
/// Host -> viewer: UTF-8 notice text (non-fatal, e.g. missing permission).
/// Both directions: UTF-8 clipboard text (max 1 MB).
pub const MSG_CLIPBOARD: u8 = 0x30;
pub const MSG_NOTICE: u8 = 0x7e;

#[derive(Debug, PartialEq)]
pub enum InputEvent {
    Move { x: f64, y: f64 },
    Button { button: u8, down: bool, clicks: u8, x: f64, y: f64 },
    Scroll { dx: i16, dy: i16 },
    Key { down: bool, vk: u16 },
    Text(String),
}

fn f32_at(b: &[u8], i: usize) -> Option<f64> {
    let v = f32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?);
    // Reject NaN/inf from a hostile or buggy viewer; clamp to the display.
    v.is_finite().then(|| (v as f64).clamp(0.0, 1.0))
}

/// Parse an input message (including its type byte). `None` = not an input
/// message or malformed; callers ignore it.
pub fn parse_input(b: &[u8]) -> Option<InputEvent> {
    Some(match *b.first()? {
        MSG_MOUSE_MOVE if b.len() == 9 => InputEvent::Move { x: f32_at(b, 1)?, y: f32_at(b, 5)? },
        MSG_MOUSE_BUTTON if b.len() == 12 => InputEvent::Button {
            button: b[1], down: b[2] != 0, clicks: b[3].clamp(1, 3), x: f32_at(b, 4)?, y: f32_at(b, 8)?,
        },
        MSG_SCROLL if b.len() == 5 => InputEvent::Scroll {
            dx: i16::from_be_bytes([b[1], b[2]]), dy: i16::from_be_bytes([b[3], b[4]]),
        },
        MSG_KEY if b.len() == 4 => InputEvent::Key { down: b[1] != 0, vk: u16::from_be_bytes([b[2], b[3]]) },
        MSG_TEXT if b.len() > 1 && b.len() <= 65 => InputEvent::Text(String::from_utf8(b[1..].to_vec()).ok()?),
        _ => return None,
    })
}

#[cfg(test)]
mod input_tests {
    use super::*;
    #[test]
    fn parses_and_rejects() {
        let mut m = vec![MSG_MOUSE_MOVE];
        m.extend(0.5f32.to_be_bytes()); m.extend(2.0f32.to_be_bytes());
        assert_eq!(parse_input(&m), Some(InputEvent::Move { x: 0.5, y: 1.0 }));
        let mut n = vec![MSG_MOUSE_MOVE];
        n.extend(f32::NAN.to_be_bytes()); n.extend(0f32.to_be_bytes());
        assert_eq!(parse_input(&n), None);
        assert_eq!(parse_input(&[MSG_KEY, 1, 0, 36]), Some(InputEvent::Key { down: true, vk: 36 }));
        assert_eq!(parse_input(&[MSG_KEY, 1, 0]), None);
        assert_eq!(parse_input(&[MSG_SCROLL, 0xff, 0xff, 0, 5]), Some(InputEvent::Scroll { dx: -1, dy: 5 }));
        assert_eq!(parse_input(&[]), None);
    }

    #[test]
    fn parses_text() {
        let mut m = vec![MSG_TEXT]; m.extend("é👍".as_bytes());
        assert_eq!(parse_input(&m), Some(InputEvent::Text("é👍".into())));
        assert_eq!(parse_input(&[MSG_TEXT]), None);
        assert_eq!(parse_input(&[MSG_TEXT, 0xff]), None);
    }
}
