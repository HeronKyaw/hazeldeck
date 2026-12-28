use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tracing::{info, warn};
use windows::Win32::Media::MediaFoundation::{
    IMFSinkWriter, MF_API_VERSION, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Video,
    MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
    MFSTARTUP_NOSOCKET,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{HSTRING, PCWSTR};

use super::capture::{build_recording_path, capture_screen_rect};

const TARGET_FPS: u32 = 24;
const FRAME_DURATION_100NS: i64 = 10_000_000 / TARGET_FPS as i64;

/// Active background MP4 (H.264) screen recording session using native Windows Media Foundation.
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
                    thread_path,
                    thread_stop,
                )
            })
            .map_err(|e| format!("failed to spawn recorder thread: {e}"))?;

        info!(
            path = %output_path.display(),
            w = rec_w,
            h = rec_h,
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

fn run_recorder_loop(
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    include_cursor: bool,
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
        writer
            .BeginWriting()
            .map_err(|e| format!("BeginWriting: {e}"))?;
    }

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let stride = (width as usize) * 4;
    let frame_interval = Duration::from_micros(1_000_000 / TARGET_FPS as u64);
    let mut sample_time: i64 = 0;
    let mut frames_written: u64 = 0;

    while !stop_flag.load(Ordering::Acquire) {
        let tick_start = Instant::now();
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
        if let Err(err) = writer.Finalize() {
            warn!(error = %err, "IMFSinkWriter::Finalize failed");
        }
    }
    info!(
        frames = frames_written,
        path = %output_path.display(),
        "finalized screen recording"
    );
    Ok(())
}
