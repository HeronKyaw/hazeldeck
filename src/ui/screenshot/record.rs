use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tracing::{info, warn};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    eConsole, eRender,
};
use windows::Win32::Media::MediaFoundation::{
    IMFSinkWriter, MF_API_VERSION, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio,
    MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive, MFSTARTUP_NOSOCKET,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{HSTRING, PCWSTR};

use super::capture::{build_recording_path, capture_screen_rect};

const TARGET_FPS: u32 = 24;
const FRAME_DURATION_100NS: i64 = 10_000_000 / TARGET_FPS as i64;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Active background MP4 (H.264 + optional AAC WASAPI loopback audio) screen recording session.
pub struct ScreenRecorder {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<PathBuf, String>>>,
    pub output_path: PathBuf,
    pub started_at: Instant,
}

impl ScreenRecorder {
    /// Starts recording the virtual-screen rectangle `(left, top, width, height)` to an H.264 MP4
    /// file inside `save_dir`.
    pub fn start(
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        include_cursor: bool,
        record_system_audio: bool,
        save_dir: PathBuf,
    ) -> Result<Self, String> {
        // H.264 requires even width and height >= 16.
        let rec_w = ((width.max(16) / 2) * 2) as u32;
        let rec_h = ((height.max(16) / 2) * 2) as u32;
        let _ = fs::create_dir_all(&save_dir);
        let output_path = build_recording_path(&save_dir);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop_flag);
        let thread_path = output_path.clone();

        let handle = thread::Builder::new()
            .name("hazeldeck-screen-rec".to_string())
            .spawn(move || {
                run_recorder_loop(
                    left,
                    top,
                    rec_w,
                    rec_h,
                    include_cursor,
                    record_system_audio,
                    thread_path,
                    thread_stop,
                )
            })
            .map_err(|e| format!("failed to spawn recorder thread: {e}"))?;

        info!(
            path = %output_path.display(),
            w = rec_w,
            h = rec_h,
            audio = record_system_audio,
            "started native MP4 screen recording"
        );

        Ok(Self {
            stop_flag,
            handle: Some(handle),
            output_path,
            started_at: Instant::now(),
        })
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// Signals the recorder thread to finish and finalize the MP4 container.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            match h.join() {
                Ok(res) => res,
                Err(_) => Err("recorder thread panicked".to_string()),
            }
        } else {
            Ok(self.output_path.clone())
        }
    }
}

impl Drop for ScreenRecorder {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[inline]
fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

struct LoopbackAudio {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    stream_index: u32,
    sample_rate: u32,
    src_channels: u16,
    src_bits: u16,
    is_float: bool,
    frames_written: u64,
}

impl LoopbackAudio {
    unsafe fn try_init(writer: &IMFSinkWriter) -> Option<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()? };
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()? };
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None).ok()? };
        let fmt_ptr = unsafe { client.GetMixFormat().ok()? };
        if fmt_ptr.is_null() {
            return None;
        }
        let wfx: WAVEFORMATEX = unsafe { *fmt_ptr };
        let is_float = wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT
            || (wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE && wfx.wBitsPerSample == 32);

        // Initialize shared-mode loopback buffer (200 ms)
        let init_res = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000,
                0,
                fmt_ptr,
                None,
            )
        };
        unsafe {
            CoTaskMemFree(Some(fmt_ptr as *const _));
        }
        if let Err(err) = init_res {
            warn!(error = %err, "WASAPI loopback Initialize failed; falling back to video-only");
            return None;
        }

        let capture: IAudioCaptureClient = unsafe { client.GetService().ok()? };

        // Media Foundation AAC encoder supports 44100 or 48000 Hz stereo PCM16 cleanly.
        let sample_rate = if wfx.nSamplesPerSec == 44100 {
            44100
        } else {
            48000
        };
        let out_channels: u32 = 2;

        // Output AAC stream
        let out_type = unsafe { MFCreateMediaType().ok()? };
        unsafe {
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).ok()?;
            out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
            out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate).ok()?;
            out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, out_channels).ok()?;
            out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000).ok()?;
        }
        let stream_index = match unsafe { writer.AddStream(&out_type) } {
            Ok(idx) => idx,
            Err(err) => {
                warn!(error = %err, "MF AAC AddStream failed; falling back to video-only");
                return None;
            }
        };

        // Input PCM16 stereo stream
        let in_type = unsafe { MFCreateMediaType().ok()? };
        let block_align = out_channels * 2;
        unsafe {
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).ok()?;
            in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
            in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate).ok()?;
            in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, out_channels).ok()?;
            in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align).ok()?;
            in_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sample_rate * block_align)
                .ok()?;
        }
        if let Err(err) = unsafe { writer.SetInputMediaType(stream_index, &in_type, None) } {
            warn!(error = %err, "MF PCM SetInputMediaType failed; falling back to video-only");
            return None;
        }

        Some(Self {
            client,
            capture,
            stream_index,
            sample_rate,
            src_channels: wfx.nChannels.max(1),
            src_bits: wfx.wBitsPerSample,
            is_float,
            frames_written: 0,
        })
    }

    unsafe fn start(&self) {
        let _ = unsafe { self.client.Start() };
    }

    unsafe fn stop(&self) {
        let _ = unsafe { self.client.Stop() };
    }

    unsafe fn drain_into_writer(&mut self, writer: &IMFSinkWriter) {
        loop {
            let packet_frames = match unsafe { self.capture.GetNextPacketSize() } {
                Ok(n) if n > 0 => n,
                _ => break,
            };
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut num_frames: u32 = 0;
            let mut flags: u32 = 0;
            if unsafe {
                self.capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
            }
            .is_err()
            {
                break;
            }
            if num_frames == 0 {
                let _ = unsafe { self.capture.ReleaseBuffer(0) };
                break;
            }

            let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null();
            let out_bytes = (num_frames as usize) * 4; // 16-bit stereo
            let mut pcm = vec![0u8; out_bytes];

            if !silent {
                let ch = self.src_channels as usize;
                if self.is_float && self.src_bits == 32 {
                    let floats = unsafe {
                        std::slice::from_raw_parts(
                            data_ptr as *const f32,
                            num_frames as usize * ch,
                        )
                    };
                    for f in 0..num_frames as usize {
                        let l = floats[f * ch].clamp(-1.0, 1.0);
                        let r = if ch >= 2 {
                            floats[f * ch + 1].clamp(-1.0, 1.0)
                        } else {
                            l
                        };
                        let li = (l * 32767.0) as i16;
                        let ri = (r * 32767.0) as i16;
                        pcm[f * 4..f * 4 + 2].copy_from_slice(&li.to_le_bytes());
                        pcm[f * 4 + 2..f * 4 + 4].copy_from_slice(&ri.to_le_bytes());
                    }
                } else if self.src_bits == 16 {
                    let samples = unsafe {
                        std::slice::from_raw_parts(
                            data_ptr as *const i16,
                            num_frames as usize * ch,
                        )
                    };
                    for f in 0..num_frames as usize {
                        let li = samples[f * ch];
                        let ri = if ch >= 2 { samples[f * ch + 1] } else { li };
                        pcm[f * 4..f * 4 + 2].copy_from_slice(&li.to_le_bytes());
                        pcm[f * 4 + 2..f * 4 + 4].copy_from_slice(&ri.to_le_bytes());
                    }
                }
            }

            let _ = unsafe { self.capture.ReleaseBuffer(num_frames) };

            if let Ok(buf) = unsafe { MFCreateMemoryBuffer(out_bytes as u32) } {
                let mut dst_ptr: *mut u8 = std::ptr::null_mut();
                if unsafe { buf.Lock(&mut dst_ptr, None, None) }.is_ok() && !dst_ptr.is_null() {
                    unsafe {
                        std::ptr::copy_nonoverlapping(pcm.as_ptr(), dst_ptr, out_bytes);
                        let _ = buf.Unlock();
                        let _ = buf.SetCurrentLength(out_bytes as u32);
                    }
                    if let Ok(sample) = unsafe { MFCreateSample() } {
                        let sample_time =
                            ((self.frames_written as i128) * 10_000_000 / self.sample_rate as i128)
                                as i64;
                        let sample_dur =
                            ((num_frames as i128) * 10_000_000 / self.sample_rate as i128) as i64;
                        unsafe {
                            let _ = sample.AddBuffer(&buf);
                            let _ = sample.SetSampleTime(sample_time);
                            let _ = sample.SetSampleDuration(sample_dur);
                            let _ = writer.WriteSample(self.stream_index, &sample);
                        }
                        self.frames_written += num_frames as u64;
                    }
                }
            }
            if packet_frames == 0 {
                break;
            }
        }
    }
}

fn run_recorder_loop(
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    include_cursor: bool,
    record_system_audio: bool,
    output_path: PathBuf,
    stop_flag: Arc<AtomicBool>,
) -> Result<PathBuf, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(err) = MFStartup(MF_API_VERSION, MFSTARTUP_NOSOCKET) {
            CoUninitialize();
            return Err(format!("MFStartup failed: {err}"));
        }

        let res = record_with_mf(
            left,
            top,
            width,
            height,
            include_cursor,
            record_system_audio,
            &output_path,
            &stop_flag,
        );

        let _ = MFShutdown();
        CoUninitialize();
        res.map(|()| output_path)
    }
}

unsafe fn record_with_mf(
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    include_cursor: bool,
    record_system_audio: bool,
    output_path: &PathBuf,
    stop_flag: &AtomicBool,
) -> Result<(), String> {
    let attrs = unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 1).map_err(|e| format!("MFCreateAttributes: {e}"))?;
        let a = a.ok_or_else(|| "MFCreateAttributes returned None".to_string())?;
        let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        a
    };

    let url = HSTRING::from(output_path.as_os_str());
    let writer: IMFSinkWriter = unsafe {
        MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, &attrs)
            .map_err(|e| format!("MFCreateSinkWriterFromURL: {e}"))?
    };

    // Output stream: H.264 video
    let out_type = unsafe { MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))? };
    let bitrate = ((width as u64 * height as u64 * 4).clamp(2_500_000, 14_000_000)) as u32;
    unsafe {
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| e.to_string())?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(TARGET_FPS, 1))
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(|e| e.to_string())?;
    }

    let stream_index = unsafe {
        writer
            .AddStream(&out_type)
            .map_err(|e| format!("AddStream: {e}"))?
    };

    // Input stream: 32-bit RGB32 (BGRA bottom-up for Media Foundation)
    let in_type = unsafe { MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))? };
    unsafe {
        in_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| e.to_string())?;
        in_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(TARGET_FPS, 1))
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(|e| e.to_string())?;

        writer
            .SetInputMediaType(stream_index, &in_type, None)
            .map_err(|e| format!("SetInputMediaType: {e}"))?;
    }

    // Optional WASAPI loopback system audio stream (AAC)
    let mut audio = if record_system_audio {
        unsafe { LoopbackAudio::try_init(&writer) }
    } else {
        None
    };

    unsafe {
        writer
            .BeginWriting()
            .map_err(|e| format!("BeginWriting: {e}"))?;
        if let Some(a) = audio.as_ref() {
            a.start();
        }
    }

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let stride = (width as usize) * 4;
    let frame_interval = Duration::from_micros(1_000_000 / TARGET_FPS as u64);
    let mut sample_time: i64 = 0;
    let mut frames_written: u64 = 0;

    while !stop_flag.load(Ordering::Acquire) {
        let tick_start = Instant::now();
        if let Some(a) = audio.as_mut() {
            unsafe {
                a.drain_into_writer(&writer);
            }
        }
        if let Some(img) = capture_screen_rect(
            left,
            top,
            width as i32,
            height as i32,
            include_cursor,
        ) {
            unsafe {
                if let Ok(buf) = MFCreateMemoryBuffer(frame_bytes as u32) {
                    let mut dst_ptr: *mut u8 = std::ptr::null_mut();
                    if buf.Lock(&mut dst_ptr, None, None).is_ok() && !dst_ptr.is_null() {
                        // Flip top-down BGRA to bottom-up RGB32 expected by MF H.264 encoder
                        for y in 0..height as usize {
                            let src_off = (height as usize - 1 - y) * stride;
                            let dst_off = y * stride;
                            std::ptr::copy_nonoverlapping(
                                img.bgra.as_ptr().add(src_off),
                                dst_ptr.add(dst_off),
                                stride,
                            );
                        }
                        let _ = buf.Unlock();
                        let _ = buf.SetCurrentLength(frame_bytes as u32);

                        if let Ok(sample) = MFCreateSample() {
                            let _ = sample.AddBuffer(&buf);
                            let _ = sample.SetSampleTime(sample_time);
                            let _ = sample.SetSampleDuration(FRAME_DURATION_100NS);
                            if let Err(err) = writer.WriteSample(stream_index, &sample) {
                                warn!(error = %err, "WriteSample failed during screen recording");
                                break;
                            }
                            sample_time += FRAME_DURATION_100NS;
                            frames_written += 1;
                        }
                    }
                }
            }
        }

        let elapsed = tick_start.elapsed();
        if elapsed < frame_interval {
            thread::sleep(frame_interval - elapsed);
        }
    }

    unsafe {
        if let Some(a) = audio.as_mut() {
            a.drain_into_writer(&writer);
            a.stop();
        }
        if let Err(err) = writer.Finalize() {
            warn!(error = %err, "IMFSinkWriter::Finalize failed");
        }
    }
    info!(
        frames = frames_written,
        has_audio = audio.is_some(),
        path = %output_path.display(),
        "finalized screen recording"
    );
    Ok(())
}
