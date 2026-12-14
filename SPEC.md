# LanView: Spec (draft v0.1)

Remote-control one Mac from another on the same LAN. A Rust **host** agent runs on the controlled Mac. The **viewer** is a web page served by the host and opened in a browser on the other Mac.

## Decisions so far
| Area | Choice |
|---|---|
| Video | ScreenCaptureKit capture, VideoToolbox H.264 hardware encode |
| Transport | WebSocket over TLS (WSS), one connection, binary framed messages |
| Auth | One-time pairing PIN shown on host, then a session token |
| Viewer | Any modern browser (Safari, Firefox, Chromium family incl. Vivaldi) via WebCodecs, canvas |
| Host UI | Menu-bar app (Rust: `tao` + `tray-icon`), also runnable headless as CLI |
| TLS certs | Auto-generated local CA by default; import your own PEM; optional ACME (Let's Encrypt) via DNS-01 |
| Resolution | Configurable: native (full Retina), scaled, or auto |
| macOS | Minimum 13 (Ventura). No support for older versions |
| v1 features | Mouse + keyboard control, clipboard sync (text), audio |
| Out of scope v1 | Multi-display picker (use main display), file transfer, internet/NAT traversal, non-Mac hosts |

## Architecture
```
Host Mac (lanview host)                       Viewer Mac (browser)
┌───────────────────────────────┐             ┌──────────────────────────┐
│ ScreenCaptureKit  -> frames   │             │ https://host.local:PORT  │
│ VideoToolbox H.264 encoder    │  WSS        │ WebCodecs VideoDecoder   │
│ SCK audio -> AAC/Opus encoder │ <=========> │ WebCodecs AudioDecoder   │
│ CGEvent input injector        │             │ canvas + input capture   │
│ NSPasteboard clipboard sync   │             │ Clipboard API            │
│ axum: static viewer + WS      │             └──────────────────────────┘
└───────────────────────────────┘
```
The host is one binary with no viewer binary. It serves the HTML/JS viewer (embedded in the binary) and the WS endpoint on the same port.

## Host components (Rust)
- **capture**: ScreenCaptureKit via the `screencapturekit` crate (or `objc2` bindings). Main display, 30–60 fps, resolution mode `native` (full pixel res, default), `scaled:<max height>`, or `auto` (drops resolution when bitrate/latency suffers). Cursor hidden in the stream and sent separately as position/shape (smoother local cursor).
- **encode**: VideoToolbox (`VTCompressionSession`) via `objc2`/`core-foundation` FFI. H.264 Baseline/Main, real-time, low-latency, no B-frames, keyframe on request and every ~2s. Output in Annex B for WebCodecs. Adaptive bitrate (start ~8 Mbps on LAN).
- **audio**: SCK audio capture (system audio), encoded as Opus or AAC-LC, 20 ms frames.
- **input**: `CGEventPost` for mouse move/click/drag/scroll and keys. Keys are sent as physical key codes plus modifiers. Coordinates are normalized (0..1) and mapped to the display. Requires Accessibility permission.
- **clipboard**: poll `NSPasteboard` changeCount, send text on change, apply remote text. Loop-guarded so an applied clip isn't echoed back.
- **menu bar** (`ui`): `tao` event loop on the main thread with `tray-icon` for the status item (NSStatusItem under the hood). Menu: status, show PIN / URL, connected viewer + disconnect, view-only toggle, resolution mode, open permissions help, quit. The tokio runtime runs on background threads. `--headless` skips the UI.
- **server**: `axum` + `tokio` + `rustls` (`axum-server`), `tokio-tungstenite` for WS (or axum's built-in WS).
- **discovery**: advertise `_lanview._tcp` over mDNS (`mdns-sd`) and print the URL. Viewing at `https://<hostname>.local:PORT` works without discovery code.

## Protocol (WS binary messages)
First byte = message type, the rest is payload.

| Type | Dir | Payload |
|---|---|---|
| `0x01 Hello` | V→H | JSON: protocol version, PIN or token, viewer capabilities |
| `0x02 Welcome` | H→V | JSON: session token, display size/scale, codec string, audio params |
| `0x10 Video` | H→V | u8 flags (keyframe), u64 pts µs, H.264 NAL data |
| `0x11 Audio` | H→V | u64 pts µs, encoded audio frame |
| `0x12 Cursor` | H→V | position + optional image (PNG) on shape change |
| `0x20 Mouse` | V→H | kind (move/down/up/scroll), x, y (f32 normalized), button, dx/dy |
| `0x21 Key` | V→H | down/up, key code, modifiers |
| `0x30 Clipboard` | both | UTF-8 text, capped (e.g. 1 MB) |
| `0x40 RequestKeyframe` | V→H | none |
| `0x41 Ping/Pong` | both | timestamp for RTT and bitrate adaptation |

Backpressure: if the WS send buffer grows, the host drops delta frames and waits for the next keyframe rather than queueing latency.

## TLS certificates
WebCodecs needs a secure context, so the host always serves HTTPS. Three modes, chosen in config:
1. **local-ca** (default, zero setup): generate a local CA and server cert (`rcgen`). Import the CA once on the viewer Mac (host offers a `/ca.pem` download page and a `security add-trusted-cert` one-liner) or click through the warning once.
2. **import**: `--cert fullchain.pem --key key.pem`, from any provider (Let's Encrypt, internal CA, mkcert). Hot-reloaded on file change.
3. **acme**: built-in renewal using `instant-acme` with the **DNS-01** challenge. TLS-ALPN-01 and HTTP-01 need the host reachable from the internet, which a LAN-only box isn't. You own a domain (e.g. `mac.home.example.com`) pointing at the host's private IP, and the host proves ownership via a TXT record. DNS providers behind a `DnsProvider` trait (`set_txt`, `delete_txt`), with a manual mode (prints the TXT record, waits) for anything else. **v1 (mandatory, shipped as experimental): deSEC.io** (REST API, token auth). **Post-v1: Cloudflare, Google Cloud DNS, AWS Route53, Azure DNS.** Certs are stored and renewed ~30 days before expiry.

With 2 or 3 and a trusted cert, no browser shows a warning, which matters most for Firefox and Safari.

## Security
- Host listens on LAN only (configurable bind address and `--port`, default 0.0.0.0:8443; unverified whether ports below 1024 work unprivileged on macOS 13+; use a high port unless tested). No auth means no stream or input.
- Cert material lives in `~/Library/Application Support/lanview/` (key files mode 0600). See TLS certificates above.
- Pairing: host prints/shows a 6-digit PIN, valid for one pairing, configurable expiry (`--pin-ttl`, default 300 s), and burned and rotated after 5 failed attempts in total (global, not per client). A success yields a random session token for reconnects.
- Single controller at a time. The host shows an indicator and a hotkey or menu option to kick the viewer / disable input.
- Input injection can be toggled to view-only.

## macOS permissions (host)
- **Screen Recording** (capture and system audio)
- **Accessibility** (input injection)
The host checks both at startup and prints clear instructions if missing. A signed or ad-hoc-signed `.app` bundle may be needed so the permission sticks (plain terminal binaries inherit Terminal's permission).

## Browser viewer
- Single embedded HTML/JS file, no build step, no browser-specific code paths where avoidable.
- WebCodecs `VideoDecoder` into a `<canvas>` (Safari 16.4+, Firefox 130+, Chromium-based all supported). Audio via `AudioDecoder` plus `AudioContext` with a small jitter buffer. The viewer feature-detects and shows a clear message if WebCodecs is missing. A WASM/MSE fallback decoder is a possible later addition, not v1.
- Keyboard: `keydown`/`keyup` forwarded as physical key codes. Pointer Lock for relative mouse when wanted. Browsers can't intercept OS-level shortcuts (Cmd+Tab, Cmd+Q, Cmd+Space), and the Keyboard Lock API is Chromium-only, so a "send shortcut" toolbar covers the gaps on every browser.
- Clipboard: sync on paste/copy events and a "sync" button. Async Clipboard API rules differ per browser (Firefox is the strictest), so user-gesture-driven sync is the baseline.
- Mouse/touch coordinates are normalized, so any canvas scaling works.

## Milestones
0. Minimum macOS 13 is assumed throughout (ScreenCaptureKit audio, modern APIs). No fallback capture path.
1. **M1: Skeleton**: cargo project, axum + rustls server, local-ca + PEM import, embedded viewer page, WS echo, PIN pairing.
2. **M2: Video**: ScreenCaptureKit → VideoToolbox → WS → WebCodecs canvas. Measure latency, test Safari/Firefox/Chrome.
3. **M3: Input**: mouse and keyboard injection, cursor handling, view-only toggle.
4. **M4: Clipboard + audio.**
5. **M5: Menu-bar UI** (tray-icon), permission checks, `.app` bundling, config file.
6. **M6: ACME DNS-01 with deSEC** (v1 requirement), mDNS, adaptive bitrate/resolution, reconnect.
7. **Post-v1:** Cloudflare, Google Cloud DNS, Route53, Azure DNS providers.

## Targets
- Glass-to-glass latency under ~100 ms on wired or good Wi-Fi LAN.
- Native Retina resolution at 30–60 fps where bandwidth allows (H.264 level 5.x for >1080p, ~15–30 Mbps), host CPU under ~15%.

## Open questions
None blocking. Decided: auto-downscale only under load, menu-bar + `--headless`, macOS 13+, deSEC first.

## Protocol: video (M2, verified headless and in a browser)

- `0x10` VIDEO_CONFIG (host to viewer): JSON `{codec,width,height}`, sent when the codec string changes. `codec` is `avc1.PPCCLL` taken from the SPS.
- `0x11` VIDEO_FRAME (host to viewer): `[flags u8 (bit0 = keyframe)][pts_us u64 BE][Annex B access unit]`. Keyframes carry SPS+PPS in-band.
- `0x12` KEYFRAME_REQ (viewer to host).
- Capture: ScreenCaptureKit main display, native pixel size capped at 4096 wide, NV12, 60 fps (SCK only delivers on change). Encode: VideoToolbox H.264 High, real-time, no B-frames, bitrate clamp(w*h*fps*0.12, 4..40 Mbit/s), keyframe every 2 s.
- Backpressure: if the send queue (8 frames) is full, drop the frame and force a keyframe; deltas are discarded until it arrives.
- The pipeline lives and dies with the session. Needs Screen Recording permission for the launching app.

## Protocol: input (M3, implemented; host side compiles + parser unit-tested, end-to-end pending user test)

Viewer -> host, big-endian, first byte = type:

| Type | Name | Payload |
|---|---|---|
| 0x20 | MOUSE_MOVE | `x f32, y f32` normalized 0..1 over the captured display |
| 0x21 | MOUSE_BUTTON | `button u8` (CG numbering: 0 left, 1 right, 2 middle, 3+ other), `down u8`, `clicks u8` (1..3), `x f32, y f32` |
| 0x22 | SCROLL | `dx i16, dy i16` pixels, positive = up/left |
| 0x23 | KEY | `down u8, vk u16` macOS virtual keycode (viewer maps `KeyboardEvent.code`, so physical keys / layout independent) |

Host -> viewer: `0x7e NOTICE` (UTF-8, non-fatal), used when Accessibility permission is missing.

Host behaviour: CGEvent posted at the HID tap; needs **Accessibility** permission (checked per session via `AXIsProcessTrusted`; without it input is disabled and the viewer is told). Malformed/NaN messages are ignored, coordinates clamped. Modifier flags derive from held modifier keys. Drag events are used while a button is held. All held keys/buttons are released when the session ends; the viewer also releases on blur/hidden.

Known limits: CapsLock not forwarded; browser-reserved shortcuts (Cmd+Q/W/T, etc.) may not be capturable (Chromium's Keyboard Lock only works in fullscreen); only the main display is controlled; no IME/non-ANSI-JIS special keys.

## Reconnect and token lifetime

- A session token stays valid for `--token-ttl` seconds (default 1800 = 30 min). The window is sliding: it is refreshed on every successful token auth and again when a session ends, so the 30 minutes count from the last disconnect and a live session never expires.
- Tokens are held in memory only; restarting the host invalidates them (the viewer then falls back to the PIN form).
- The viewer auto-reconnects with its stored token after an unexpected drop, and stops if the host rejects the token.
- The host drops a viewer that sends nothing for 10 s (the viewer pings), so a half-open connection cannot hold the single-controller slot.

## Audio and clipboard (M4)

**Audio.** ScreenCaptureKit delivers 48 kHz stereo float PCM (the host's own audio is excluded). The host encodes it with
AudioToolbox to AAC-LC at 128 kbit/s in 1024-frame packets. Messages:
- `0x13` AUDIO_CONFIG (host to viewer, sent once before the first packet): JSON `{codec:"mp4a.40.2", sampleRate:48000, channels:2, description:"<hex AudioSpecificConfig>"}`.
- `0x14` AUDIO_FRAME: `[pts_us u64][raw AAC packet]`. The pts uses the same clock as video.

The viewer decodes with WebCodecs `AudioDecoder` and schedules buffers gaplessly on an `AudioContext` with about 80 ms of lead.
It drops audio when more than 350 ms ahead. Browsers keep the context suspended until a user gesture, so the first click or key press
unlocks sound. If the host's audio encoder fails to start, video still works and no audio is sent.

**Clipboard (text only, max 1 MB).** `0x30` CLIPBOARD, in both directions, payload is UTF-8 text.
- Host to viewer: the host polls `NSPasteboard.changeCount` every 250 ms. Existing contents at connect time are not sent.
- Viewer to host: the viewer reads `navigator.clipboard` on focus or canvas click only when the browser has already granted `clipboard-read` (Chromium). It never triggers a permission prompt on click; otherwise the "Paste to host" button is the way.
- Both sides remember the last synced text, so a value is never echoed back.

## To verify later

Verified by the user: keyboard input and audio transfer. Implemented but not yet tested on real hardware:
- M3: mouse and keyboard injection (needs Accessibility permission), the single-controller limit, `--port`.
- M4 audio: host capture, AAC encode, and playback in the viewer (also check A/V sync and the first-gesture unlock).
- M4 clipboard: both directions, especially from a mobile browser (taps, permission prompts, input lag). Plan: add "Paste to host" and "Copy from host" buttons in M5.
- Viewer behaviour in Safari, Firefox and Vivaldi, and the viewer JavaScript has never been syntax-checked automatically.

## Mobile input (M5, unverified)
- Touch: tap = click (double/triple tap = multi-click), long-press (500 ms) = right click, one-finger drag = left drag, two-finger drag = scroll, pinch = local zoom (pan with two fingers while zoomed; pinch back to 1x to scroll again).
- Keyboard button opens a hidden input; text is sent as `0x24` TEXT messages (UTF-8, max 64 bytes) typed via CGEvent unicode strings; Backspace/Enter/Tab/Esc/arrows are sent as key events.
- "Paste to host" / "Copy from host" buttons replace reliance on focus-triggered clipboard reads. RTT is shown in the toolbar.
- To verify on a phone: tap accuracy, scroll direction/speed, backspace on an empty field (some Android keyboards send keyCode 229), IME composition.
