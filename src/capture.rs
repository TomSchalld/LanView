//! ScreenCaptureKit display capture feeding the H.264 encoder.
#![allow(deprecated)] // objc2 renamed the C function wrappers to methods; both work.

use std::{sync::mpsc, time::Duration};

use anyhow::{anyhow, bail, Result};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, AllocAnyThread, DefinedClass,
};
use objc2_core_graphics::CGDisplayCopyDisplayMode;
use objc2_core_media::{CMSampleBuffer, CMSampleBufferGetImageBuffer, CMSampleBufferGetPresentationTimeStamp, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::*;
use tokio::sync::mpsc::Sender;

use crate::audio::{AudioEncoder, AudioPacket};
use crate::encode::{EncodedFrame, Encoder};

/// H.264 hardware encoders top out around 4096 px wide.
const MAX_W: usize = 4096;
const FPS: u32 = 60;
/// NV12 video range ('420v'), the encoder's native input.
const PIXEL_FORMAT_420V: u32 = 0x34323076;

pub struct Capture {
    stream: Retained<SCStream>,
    _out: Retained<Output>,
    pub encoder: std::sync::Arc<Encoder>,
    pub width: usize,
    pub height: usize,
}

// SCStream start/stop are documented thread-safe; the output object only touches the Arc<Encoder>.
unsafe impl Send for Capture {}

pub struct Ivars {
    encoder: std::sync::Arc<Encoder>,
    audio: Option<AudioEncoder>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MacViewerOutput"]
    #[ivars = Ivars]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Audio {
                if let Some(a) = &self.ivars().audio {
                    a.push(sample);
                }
                return;
            }
            if kind != SCStreamOutputType::Screen {
                return;
            }
            // Idle/blank frames carry no image buffer.
            let Some(img) = (unsafe { CMSampleBufferGetImageBuffer(sample) }) else { return };
            let pts = unsafe { CMSampleBufferGetPresentationTimeStamp(sample) };
            let dur = unsafe { CMTime::new(1, FPS as i32) };
            if let Err(e) = self.ivars().encoder.encode(img.as_ref(), pts, dur) {
                tracing::warn!("encode: {e}");
            }
        }
    }
);

fn wait<T>(rx: mpsc::Receiver<T>, what: &str) -> Result<T> {
    rx.recv_timeout(Duration::from_secs(10)).map_err(|_| anyhow!("timed out: {what}"))
}

/// Starts capturing the main display. Blocks briefly; call from `spawn_blocking`.
pub fn start(tx: Sender<EncodedFrame>, atx: Sender<AudioPacket>) -> Result<Capture> {
    // 1. Find the main display (fails if Screen Recording is not permitted).
    let (ctx_tx, ctx_rx) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        let r = unsafe { content.as_ref() }
            .and_then(|c| unsafe { c.displays() }.firstObject())
            .ok_or_else(|| {
                unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_default()
            });
        let _ = ctx_tx.send(r);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    let display = wait(ctx_rx, "listing displays")?
        .map_err(|e| anyhow!("cannot list displays (is Screen Recording permitted?) {e}"))?;

    // 2. Native pixel size (SCDisplay reports points), capped for H.264.
    let id = unsafe { display.displayID() };
    let (mut w, mut h) = match CGDisplayCopyDisplayMode(id) {
        Some(m) => (objc2_core_graphics::CGDisplayMode::pixel_width(Some(&m)),
                    objc2_core_graphics::CGDisplayMode::pixel_height(Some(&m))),
        None => (unsafe { display.width() } as usize, unsafe { display.height() } as usize),
    };
    if w > MAX_W {
        h = h * MAX_W / w;
        w = MAX_W;
    }
    w &= !1;
    h &= !1;
    if w == 0 || h == 0 {
        bail!("display has zero size");
    }

    let bitrate = ((w * h) as f64 * FPS as f64 * 0.12).clamp(4e6, 40e6) as i64;
    let encoder = std::sync::Arc::new(Encoder::new(w, h, FPS, bitrate, tx)?);

    // 3. Configure and start the stream.
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new())
    };
    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setWidth(w);
        cfg.setHeight(h);
        cfg.setMinimumFrameInterval(CMTime::new(1, FPS as i32));
        cfg.setPixelFormat(PIXEL_FORMAT_420V);
        cfg.setShowsCursor(true);
        cfg.setQueueDepth(5);
        cfg.setCapturesAudio(true);
        cfg.setSampleRate(crate::audio::SAMPLE_RATE as isize);
        cfg.setChannelCount(crate::audio::CHANNELS as isize);
        cfg.setExcludesCurrentProcessAudio(true);
    }
    let audio = match AudioEncoder::new(atx) {
        Ok(a) => Some(a),
        Err(e) => {
            tracing::warn!("audio disabled: {e}");
            None
        }
    };
    let out: Retained<Output> = {
        let this = Output::alloc().set_ivars(Ivars { encoder: encoder.clone(), audio });
        unsafe { msg_send![super(this), init] }
    };
    let stream = unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &cfg, None) };
    let queue = DispatchQueue::new("macviewer.capture", None);
    unsafe {
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*out),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|e| anyhow!("addStreamOutput: {}", e.localizedDescription()))?;
    }
    if out.ivars().audio.is_some() {
        let aq = DispatchQueue::new("macviewer.audio", None);
        unsafe {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*out),
                    SCStreamOutputType::Audio,
                    Some(&aq),
                )
                .map_err(|e| anyhow!("addStreamOutput(audio): {}", e.localizedDescription()))?;
        }
    }
    let (st_tx, st_rx) = mpsc::channel();
    let done = RcBlock::new(move |err: *mut NSError| {
        let _ = st_tx.send(unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()));
    });
    unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
    if let Some(e) = wait(st_rx, "starting capture")? {
        bail!("startCapture: {e}");
    }
    tracing::info!("capture started {w}x{h} @{FPS}fps, {} Mbit/s", bitrate / 1_000_000);
    Ok(Capture { stream, _out: out, encoder, width: w, height: h })
}

impl Drop for Capture {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |_e: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = rx.recv_timeout(Duration::from_secs(3));
        tracing::info!("capture stopped");
    }
}
