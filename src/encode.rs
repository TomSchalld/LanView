//! VideoToolbox H.264 hardware encoder producing Annex B access units.
#![allow(deprecated)] // objc2 renamed the C function wrappers to methods; both work.

use std::{
    ffi::c_void,
    ptr::{null, null_mut, NonNull},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{bail, Result};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    kCMVideoCodecType_H264, CMBlockBufferGetDataPointer, CMSampleBuffer, CMSampleBufferGetDataBuffer,
    CMSampleBufferGetFormatDescription, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
};
use objc2_core_video::CVImageBuffer;
use objc2_video_toolbox::*;
use tokio::sync::mpsc::Sender;

pub struct EncodedFrame {
    pub key: bool,
    pub pts_us: u64,
    /// Annex B; keyframes are prefixed with SPS+PPS.
    pub data: Vec<u8>,
    /// WebCodecs codec string, set on keyframes.
    pub codec: Option<String>,
}

struct Ctx {
    tx: Sender<EncodedFrame>,
    /// Set after a dropped frame: discard deltas until the next keyframe.
    need_key: AtomicBool,
    force_key: AtomicBool,
}

pub struct Encoder {
    session: CFRetained<VTCompressionSession>,
    ctx: Box<Ctx>,
}

// The session is thread-safe per VideoToolbox docs; ctx uses atomics + a Sender.
unsafe impl Send for Encoder {}
unsafe impl Sync for Encoder {}

fn check(what: &str, status: i32) -> Result<()> {
    if status != 0 {
        bail!("{what} failed (OSStatus {status})");
    }
    Ok(())
}

fn set(session: &VTCompressionSession, key: &CFString, val: &CFType) -> Result<()> {
    let st = unsafe { VTSessionSetProperty(session.as_ref(), key, Some(val)) };
    check("VTSessionSetProperty", st)
}

impl Encoder {
    pub fn new(width: usize, height: usize, fps: u32, bitrate: i64, tx: Sender<EncodedFrame>) -> Result<Self> {
        let ctx = Box::new(Ctx { tx, need_key: AtomicBool::new(false), force_key: AtomicBool::new(false) });
        let mut out: *mut VTCompressionSession = null_mut();
        let st = unsafe {
            VTCompressionSession::create(
                None,
                width as i32,
                height as i32,
                kCMVideoCodecType_H264,
                None,
                None,
                None,
                Some(output_cb),
                &*ctx as *const Ctx as *mut c_void,
                NonNull::new(&mut out).unwrap(),
            )
        };
        check("VTCompressionSessionCreate", st)?;
        let Some(ptr) = NonNull::new(out) else { bail!("no session") };
        let session = unsafe { CFRetained::from_raw(ptr) };

        unsafe {
            set(&session, kVTCompressionPropertyKey_RealTime, CFBoolean::new(true))?;
            set(&session, kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false))?;
            set(&session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel)?;
            set(&session, kVTCompressionPropertyKey_AverageBitRate, &CFNumber::new_i64(bitrate))?;
            set(&session, kVTCompressionPropertyKey_ExpectedFrameRate, &CFNumber::new_i32(fps as i32))?;
            // Safety-net keyframe every 2 s; extra ones are forced on demand.
            set(&session, kVTCompressionPropertyKey_MaxKeyFrameInterval, &CFNumber::new_i32(fps as i32 * 2))?;
            check("prepare", VTCompressionSessionPrepareToEncodeFrames(&session))?;
        }
        Ok(Self { session, ctx })
    }

    pub fn request_keyframe(&self) {
        self.ctx.force_key.store(true, Ordering::SeqCst);
    }

    pub fn encode(&self, image: &CVImageBuffer, pts: CMTime, duration: CMTime) -> Result<()> {
        let props = if self.ctx.force_key.swap(false, Ordering::SeqCst) {
            Some(CFDictionary::<CFString, CFType>::from_slices(
                &[unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }],
                &[CFBoolean::new(true).as_ref()],
            ))
        } else {
            None
        };
        let st = unsafe {
            VTCompressionSessionEncodeFrame(
                &self.session,
                image,
                pts,
                duration,
                props.as_deref().map(|d| d.as_opaque()),
                null_mut(),
                null_mut(),
            )
        };
        check("EncodeFrame", st)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            // Flush so no callback runs after ctx is freed, then tear down.
            VTCompressionSessionCompleteFrames(&self.session, CMTime { value: 0, timescale: 0, flags: objc2_core_media::CMTimeFlags(0), epoch: 0 });
            VTCompressionSessionInvalidate(&self.session);
        }
    }
}

const START: [u8; 4] = [0, 0, 0, 1];

unsafe extern "C-unwind" fn output_cb(
    refcon: *mut c_void,
    _src: *mut c_void,
    status: i32,
    _flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    if status != 0 || sample.is_null() || refcon.is_null() {
        return;
    }
    let ctx = unsafe { &*(refcon as *const Ctx) };
    let sample = unsafe { &*sample };
    let Some(block) = (unsafe { CMSampleBufferGetDataBuffer(sample) }) else { return };

    let (mut len, mut total, mut p): (usize, usize, *mut i8) = (0, 0, null_mut());
    if unsafe { CMBlockBufferGetDataPointer(block.as_ref(), 0, &mut len, &mut total, &mut p) } != 0
        || p.is_null()
        || len != total
    {
        return;
    }
    let avcc = unsafe { std::slice::from_raw_parts(p as *const u8, total) };

    // AVCC (4-byte length prefix) -> Annex B, noting whether an IDR slice is present.
    let mut body = Vec::with_capacity(total + 8);
    let mut key = false;
    let mut i = 0;
    while i + 4 <= avcc.len() {
        let n = u32::from_be_bytes(avcc[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        if n == 0 || i + n > avcc.len() {
            return;
        }
        if avcc[i] & 0x1f == 5 {
            key = true;
        }
        body.extend_from_slice(&START);
        body.extend_from_slice(&avcc[i..i + n]);
        i += n;
    }

    let mut data = Vec::new();
    let mut codec = None;
    if key {
        let Some(fd) = (unsafe { CMSampleBufferGetFormatDescription(sample) }) else { return };
        for idx in 0..2 {
            let (mut ptr, mut size): (*const u8, usize) = (null(), 0);
            let st = unsafe {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    fd.as_ref(), idx, &mut ptr, &mut size, null_mut(), null_mut(),
                )
            };
            if st != 0 || ptr.is_null() {
                return;
            }
            let ps = unsafe { std::slice::from_raw_parts(ptr, size) };
            if idx == 0 && ps.len() >= 4 {
                codec = Some(format!("avc1.{:02x}{:02x}{:02x}", ps[1], ps[2], ps[3]));
            }
            data.extend_from_slice(&START);
            data.extend_from_slice(ps);
        }
        ctx.need_key.store(false, Ordering::SeqCst);
    } else if ctx.need_key.load(Ordering::SeqCst) {
        return;
    }
    data.extend_from_slice(&body);

    let pts = unsafe { objc2_core_media::CMSampleBufferGetPresentationTimeStamp(sample) };
    let pts_us = if pts.timescale > 0 { (pts.value.max(0) as u128 * 1_000_000 / pts.timescale as u128) as u64 } else { 0 };

    if ctx.tx.try_send(EncodedFrame { key, pts_us, data, codec }).is_err() {
        // Viewer too slow: drop, and resync with a keyframe.
        ctx.need_key.store(true, Ordering::SeqCst);
        ctx.force_key.store(true, Ordering::SeqCst);
    }
}
