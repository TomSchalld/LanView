//! System-audio capture path: ScreenCaptureKit PCM -> AAC-LC (AudioToolbox hardware/software encoder).
#![allow(deprecated)] // objc2 keeps the C-style names alongside the new method wrappers.

use std::{ffi::c_void, ptr::NonNull, sync::Mutex};

use anyhow::{bail, Result};
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMBlockBuffer, CMSampleBuffer, CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer, CMSampleBufferGetPresentationTimeStamp};
use tokio::sync::mpsc::Sender;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
const FRAMES_PER_PACKET: usize = 1024;
const BITRATE: u32 = 128_000;
/// AudioSpecificConfig for AAC-LC, 48 kHz, stereo: objectType=2, freqIdx=3, channelCfg=2.
pub const AUDIO_SPECIFIC_CONFIG: [u8; 2] = [0x11, 0x90];

pub struct AudioPacket {
    pub pts_us: u64,
    pub data: Vec<u8>,
}

struct State {
    conv: AudioConverterRef,
    l: Vec<f32>,
    r: Vec<f32>,
    /// pts (microseconds) of the first pending sample.
    base_us: u64,
}

pub struct AudioEncoder {
    st: Mutex<State>,
    tx: Sender<AudioPacket>,
}

// The converter is only used under the mutex.
unsafe impl Send for AudioEncoder {}
unsafe impl Sync for AudioEncoder {}

impl AudioEncoder {
    pub fn new(tx: Sender<AudioPacket>) -> Result<Self> {
        let src = AudioStreamBasicDescription {
            mSampleRate: SAMPLE_RATE as f64,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: CHANNELS,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let dst = AudioStreamBasicDescription {
            mSampleRate: SAMPLE_RATE as f64,
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 2, // kMPEG4Object_AAC_LC
            mBytesPerPacket: 0,
            mFramesPerPacket: FRAMES_PER_PACKET as u32,
            mBytesPerFrame: 0,
            mChannelsPerFrame: CHANNELS,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut conv: AudioConverterRef = std::ptr::null_mut();
        let st = unsafe { AudioConverterNew(NonNull::from(&src), NonNull::from(&dst), NonNull::from(&mut conv)) };
        if st != 0 || conv.is_null() {
            bail!("AudioConverterNew failed: {st}");
        }
        let br = BITRATE;
        let st = unsafe {
            AudioConverterSetProperty(conv, kAudioConverterEncodeBitRate, 4, NonNull::from(&br).cast())
        };
        if st != 0 {
            tracing::warn!("AAC bitrate not set ({st}); using the encoder default");
        }
        Ok(Self { st: Mutex::new(State { conv, l: Vec::new(), r: Vec::new(), base_us: 0 }), tx })
    }

    /// Feeds one ScreenCaptureKit audio buffer (32-bit float PCM, planar or interleaved stereo).
    pub fn push(&self, sample: &CMSampleBuffer) {
        #[repr(C)]
        struct Abl {
            n: u32,
            bufs: [AudioBuffer; 2],
        }
        let mut abl = Abl { n: 0, bufs: [AudioBuffer { mNumberChannels: 0, mDataByteSize: 0, mData: std::ptr::null_mut() }; 2] };
        let mut needed = 0usize;
        let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
        let st = unsafe {
            CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
                sample,
                &mut needed,
                &mut abl as *mut Abl as *mut AudioBufferList,
                std::mem::size_of::<Abl>(),
                None,
                None,
                1, // assure 16-byte alignment
                &mut block,
            )
        };
        // Keep the PCM memory alive until we've copied it out.
        let _keep = NonNull::new(block).map(|b| unsafe { CFRetained::from_raw(b) });
        if st != 0 || abl.n == 0 || abl.n > 2 {
            return;
        }
        let pts = unsafe { CMSampleBufferGetPresentationTimeStamp(sample) };
        let pts_us = if pts.timescale > 0 { (pts.value.max(0) as u128 * 1_000_000 / pts.timescale as u128) as u64 } else { 0 };

        let mut g = self.st.lock().unwrap();
        if g.l.is_empty() {
            g.base_us = pts_us;
        }
        let rd = |b: &AudioBuffer| -> &[f32] {
            if b.mData.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(b.mData as *const f32, b.mDataByteSize as usize / 4) } }
        };
        if abl.n == 2 {
            // Planar: one channel per buffer.
            let (l, r) = (rd(&abl.bufs[0]), rd(&abl.bufs[1]));
            let n = l.len().min(r.len());
            g.l.extend_from_slice(&l[..n]);
            g.r.extend_from_slice(&r[..n]);
        } else if abl.bufs[0].mNumberChannels == 2 {
            for c in rd(&abl.bufs[0]).chunks_exact(2) {
                g.l.push(c[0]);
                g.r.push(c[1]);
            }
        } else {
            // Mono: duplicate.
            let m = rd(&abl.bufs[0]).to_vec();
            g.l.extend_from_slice(&m);
            g.r.extend_from_slice(&m);
        }

        while g.l.len() >= FRAMES_PER_PACKET {
            let pts_us = g.base_us;
            match encode_packet(&mut g) {
                Some(data) => {
                    // A full queue means the socket is behind; dropping audio beats growing latency.
                    let _ = self.tx.try_send(AudioPacket { pts_us, data });
                }
                None => {}
            }
            g.l.drain(..FRAMES_PER_PACKET);
            g.r.drain(..FRAMES_PER_PACKET);
            g.base_us += FRAMES_PER_PACKET as u64 * 1_000_000 / SAMPLE_RATE as u64;
        }
    }
}

struct Feed {
    l: *mut f32,
    r: *mut f32,
    frames: u32,
    done: bool,
}

unsafe extern "C-unwind" fn feed_cb(
    _conv: AudioConverterRef,
    io_packets: NonNull<u32>,
    io_data: NonNull<AudioBufferList>,
    _desc: *mut *mut AudioStreamPacketDescription,
    user: *mut c_void,
) -> i32 {
    let f = unsafe { &mut *(user as *mut Feed) };
    let list = io_data.as_ptr();
    if f.done {
        unsafe { *io_packets.as_ptr() = 0 };
        return 0;
    }
    f.done = true;
    unsafe {
        *io_packets.as_ptr() = f.frames;
        (*list).mNumberBuffers = 2;
        let bufs = (*list).mBuffers.as_mut_ptr();
        for (i, p) in [f.l, f.r].into_iter().enumerate() {
            *bufs.add(i) = AudioBuffer { mNumberChannels: 1, mDataByteSize: f.frames * 4, mData: p as *mut c_void };
        }
    }
    0
}

fn encode_packet(g: &mut State) -> Option<Vec<u8>> {
    let mut feed = Feed { l: g.l.as_mut_ptr(), r: g.r.as_mut_ptr(), frames: FRAMES_PER_PACKET as u32, done: false };
    let mut out = vec![0u8; 4096];
    // AudioBufferList with room for exactly one buffer.
    let mut list = AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer { mNumberChannels: CHANNELS, mDataByteSize: out.len() as u32, mData: out.as_mut_ptr() as *mut c_void }],
    };
    let mut packets = 1u32;
    let mut desc = AudioStreamPacketDescription { mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: 0 };
    let st = unsafe {
        AudioConverterFillComplexBuffer(
            g.conv,
            Some(feed_cb),
            &mut feed as *mut Feed as *mut c_void,
            NonNull::from(&mut packets),
            NonNull::from(&mut list),
            &mut desc,
        )
    };
    let n = list.mBuffers[0].mDataByteSize as usize;
    if st != 0 || packets == 0 || n == 0 || n > out.len() {
        tracing::warn!("AAC encode failed: status {st}");
        return None;
    }
    out.truncate(n);
    Some(out)
}

impl Drop for AudioEncoder {
    fn drop(&mut self) {
        if let Ok(g) = self.st.lock() {
            unsafe { AudioConverterDispose(g.conv) };
        }
    }
}
