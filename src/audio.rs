//! Capturing sound: the microphone ("You") and, on macOS, the computer's own
//! output such as the other people on a call ("Them").
//!
//! Both sides are captured
//! mono at 48 kHz (main.js native-audio.ts `s = 48e3`), call audio is cut into
//! 50 ms chunks (audiotee `chunkDurationMs: 50`), a buffer never holds more
//! than 10 s of audio and drops what doesn't fit (audiotee AudioBuffer.append
//! 0x1000086a8 / init 0x100008548), and silent capture is reported as a stall.

use crate::speech::{AudioChunk, SpeechCmd};
use crate::{Ev, Speaker};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Capture rate for both sides (main.js `let s = 48e3`).
pub const CAPTURE_RATE: u32 = 48_000;
/// Call-audio chunk length (main.js `chunkDurationMs: 50`).
pub const CHUNK_MS: u32 = 50;
/// audiotee rejects chunk lengths outside 0 < d <= 5 s (AudioTee.run 0x10000415c).
const MAX_CHUNK_MS: u32 = 5_000;
/// Rates audiotee accepts (table at 0x100020968: count 7, then f64 values).
pub const ALLOWED_RATES: [u32; 7] = [8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000];
/// The buffer holds at most this many seconds (AudioBuffer init 0x100008548).
const MAX_BUFFER_SECS: usize = 10;

// Stall checks (main.js MicRecordingService / SystemRecordingService).
const MIC_FIRST_CHUNK_TIMEOUT: Duration = Duration::from_secs(10);
const MIC_HEALTH_EVERY: Duration = Duration::from_secs(15);
const MIC_STALL_AFTER: Duration = Duration::from_secs(30);
const MIC_STALL_CHECKS: u32 = 2;
const SYSTEM_HEALTH_EVERY: Duration = Duration::from_secs(10);
const SYSTEM_STALL_AFTER: Duration = Duration::from_secs(15);

/// While this lives, sound is being captured. Dropping it stops capture.
pub struct Capture {
    _stops: Vec<Sender<()>>,
}

/// A valid capture rate: 48 kHz unless the device can't, in
/// which case audiotee keeps the device's own format.
pub fn pick_rate(wanted: u32, device_rate: u32) -> u32 {
    if ALLOWED_RATES.contains(&wanted) {
        wanted
    } else {
        device_rate
    }
}

/// Cuts incoming samples into fixed chunks, like audiotee's AudioBuffer:
/// chunk = rate x chunk length frames; total kept <= 10 s; overflow dropped.
pub struct Chunker {
    rate: u32,
    frames_per_chunk: usize,
    max_frames: usize,
    buf: Vec<f32>,
    pub dropped: u64,
}

impl Chunker {
    pub fn new(rate: u32, chunk_ms: u32) -> Self {
        let chunk_ms = chunk_ms.clamp(1, MAX_CHUNK_MS);
        let frames_per_chunk = ((rate as u64 * chunk_ms as u64) / 1000).max(1) as usize;
        Self {
            rate,
            frames_per_chunk,
            max_frames: rate as usize * MAX_BUFFER_SECS,
            buf: Vec::new(),
            dropped: 0,
        }
    }

    /// Add samples; returns the full chunks now ready.
    pub fn push(&mut self, data: &[f32]) -> Vec<Vec<f32>> {
        if self.buf.len() + data.len() > self.max_frames {
            // "Audio buffer overflow": the new data is dropped.
            self.dropped += data.len() as u64;
        } else {
            self.buf.extend_from_slice(data);
        }
        let mut out = Vec::new();
        while self.buf.len() >= self.frames_per_chunk {
            out.push(self.buf.drain(..self.frames_per_chunk).collect());
        }
        out
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
}

/// Loudest sample since last read, per side (x 1e6), for the audio check.
pub static PEAK: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// Samples received per side, for the audio check.
pub static SAMPLES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether any non-silent sample has arrived since capture started, per side.
/// macOS hands a blocked app pure zeros instead of an error.
pub static HEARD: [std::sync::atomic::AtomicBool; 2] =
    [std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false)];
const BLOCKED_AFTER: Duration = Duration::from_secs(3);
pub const MIC_BLOCKED: &str = "Microphone is blocked: allow Halo in System Settings > Privacy & Security > Microphone, then restart Halo";

/// Latest loudness per side (x 1e6), for the meter on the recording bar.
pub static LEVEL: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

fn note_level(side: usize, data: &[f32]) {
    let peak = data.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    LEVEL[side].store((peak * 1e6) as u64, Ordering::Relaxed);
    if peak > 0.0 {
        HEARD[side].store(true, Ordering::Relaxed);
    }
    PEAK[side].fetch_max((peak * 1e6) as u64, Ordering::Relaxed);
    SAMPLES[side].fetch_add(data.len() as u64, Ordering::Relaxed);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn start(speech: Sender<SpeechCmd>, ev: Sender<Ev>, ctx: eframe::egui::Context) -> Capture {
    let mut stops = Vec::new();

    let (stop_tx, stop_rx) = channel::<()>();
    stops.push(stop_tx);
    {
        let speech = speech.clone();
        let ev = ev.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = mic_thread(stop_rx, speech, ev.clone(), ctx.clone());
            if let Err(e) = res {
                let _ = ev.send(Ev::Mic(Err(e)));
                ctx.request_repaint();
            }
        });
    }

    #[cfg(target_os = "macos")]
    {
        let (stop_tx, stop_rx) = channel::<()>();
        stops.push(stop_tx);
        std::thread::spawn(move || {
            let res = system::run(stop_rx, speech, ev.clone(), ctx.clone());
            if let Err(e) = res {
                let _ = ev.send(Ev::System(Err(e)));
                ctx.request_repaint();
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ev.send(Ev::System(Err(
            "Hearing the other side of a call isn't available on this system yet".into(),
        )));
    }

    Capture { _stops: stops }
}

fn stall(ev: &Sender<Ev>, ctx: &eframe::egui::Context, speaker: Speaker, msg: Option<&str>) {
    let _ = ev.send(Ev::Stall(speaker, msg.map(str::to_string)));
    ctx.request_repaint();
}

fn mic_thread(
    stop: Receiver<()>,
    speech: Sender<SpeechCmd>,
    ev: Sender<Ev>,
    ctx: eframe::egui::Context,
) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "No microphone found".to_string())?;
    // Use the microphone exactly as it's set up now. Asking for another rate
    // makes macOS try to switch the device itself, which fails (or disturbs a
    // call) when another app is using it. Like audiotee, keep the device's own
    // format; the speech engine converts to 16 kHz.
    let config = device
        .default_input_config()
        .map_err(|e| format!("Couldn't open the microphone: {e}"))?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let format = config.sample_format();
    let stream_cfg: cpal::StreamConfig = config.into();

    let last_chunk = Arc::new(AtomicU64::new(0));
    let chunker = Arc::new(Mutex::new(Chunker::new(rate, CHUNK_MS)));

    fn send<T: Copy>(
        speech: &Sender<SpeechCmd>,
        chunker: &Mutex<Chunker>,
        last: &AtomicU64,
        data: &[T],
        channels: usize,
        conv: impl Fn(T) -> f32,
    ) {
        let ch = channels.max(1);
        let mono: Vec<f32> = data
            .chunks(ch)
            .map(|f| f.iter().map(|s| conv(*s)).sum::<f32>() / ch as f32)
            .collect();
        last.store(now_ms(), Ordering::Relaxed);
        let Ok(mut c) = chunker.lock() else { return };
        let rate = c.rate();
        note_level(0, &mono);
        for chunk in c.push(&mono) {
            let _ = speech.send(SpeechCmd::Audio(AudioChunk {
                speaker: Speaker::You,
                rate,
                data: chunk,
            }));
        }
    }

    let err_fn = |e: cpal::Error| eprintln!("microphone: {e}");
    let (s, c, l) = (speech.clone(), chunker.clone(), last_chunk.clone());
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            stream_cfg,
            move |d: &[f32], _: &cpal::InputCallbackInfo| send(&s, &c, &l, d, channels, |x| x),
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            stream_cfg,
            move |d: &[i16], _: &cpal::InputCallbackInfo| {
                send(&s, &c, &l, d, channels, |x| x as f32 / 32768.0)
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I32 => device.build_input_stream(
            stream_cfg,
            move |d: &[i32], _: &cpal::InputCallbackInfo| {
                send(&s, &c, &l, d, channels, |x| x as f32 / 2147483648.0)
            },
            err_fn,
            None,
        ),
        other => return Err(format!("Unsupported microphone format {other}")),
    }
    .map_err(|e| format!("Couldn't start the microphone: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("Couldn't start the microphone: {e}"))?;

    let _ = ev.send(Ev::Mic(Ok(())));
    ctx.request_repaint();

    // Health checks until the capture is dropped.
    HEARD[0].store(false, Ordering::Relaxed);
    let mut blocked_shown = false;
    let started = Instant::now();
    let mut first_reported = false;
    let mut stalled_checks = 0u32;
    let mut next_health = Instant::now() + MIC_HEALTH_EVERY;
    let mut showing = false;
    loop {
        match stop.recv_timeout(Duration::from_millis(500)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
        let last = last_chunk.load(Ordering::Relaxed);
        let heard = HEARD[0].load(Ordering::Relaxed);
        if last != 0 && !heard && !blocked_shown && started.elapsed() >= BLOCKED_AFTER {
            blocked_shown = true;
            showing = true;
            stall(&ev, &ctx, Speaker::You, Some(MIC_BLOCKED));
        } else if blocked_shown && heard {
            blocked_shown = false;
            showing = false;
            stall(&ev, &ctx, Speaker::You, None);
        }
        if last == 0 {
            if !first_reported && started.elapsed() >= MIC_FIRST_CHUNK_TIMEOUT {
                first_reported = true;
                showing = true;
                stall(&ev, &ctx, Speaker::You, Some("No sound from the microphone yet"));
            }
        } else if showing && !blocked_shown && now_ms().saturating_sub(last) < 1_000 {
            showing = false;
            stalled_checks = 0;
            stall(&ev, &ctx, Speaker::You, None);
        }
        if Instant::now() >= next_health {
            next_health += MIC_HEALTH_EVERY;
            let quiet = last != 0 && now_ms().saturating_sub(last) > MIC_STALL_AFTER.as_millis() as u64;
            if quiet {
                stalled_checks += 1;
                if stalled_checks == MIC_STALL_CHECKS {
                    showing = true;
                    stall(&ev, &ctx, Speaker::You, Some("No sound from the microphone for 30 seconds"));
                }
            } else {
                stalled_checks = 0;
            }
        }
    }
    drop(stream);
    if let Ok(c) = chunker.lock() {
        if c.dropped > 0 {
            eprintln!("microphone: audio buffer overflow, {} samples dropped", c.dropped);
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use screencapturekit::prelude::*;

    struct AudioOut {
        speech: Sender<SpeechCmd>,
        chunker: Mutex<Chunker>,
        last: Arc<AtomicU64>,
    }

    impl SCStreamOutputTrait for AudioOut {
        fn did_output_sample_buffer(&self, sample: CMSampleBuffer, kind: SCStreamOutputType) {
            if !matches!(kind, SCStreamOutputType::Audio) {
                return;
            }
            if let Ok(list) = sample.audio_buffer_list() {
                // Mono, 32-bit float, 48 kHz (as configured below).
                if let Some(buf) = (&list).into_iter().next() {
                    let data = buf.data();
                    if data.is_empty() {
                        return;
                    }
                    let samples: Vec<f32> = data
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    self.last.store(now_ms(), Ordering::Relaxed);
                    let Ok(mut c) = self.chunker.lock() else { return };
                    let rate = c.rate();
                    note_level(1, &samples);
                    for chunk in c.push(&samples) {
                        let _ = self.speech.send(SpeechCmd::Audio(AudioChunk {
                            speaker: Speaker::Them,
                            rate,
                            data: chunk,
                        }));
                    }
                }
            }
        }
    }

    struct Ignore;
    impl SCStreamOutputTrait for Ignore {
        fn did_output_sample_buffer(&self, _s: CMSampleBuffer, _k: SCStreamOutputType) {}
    }

    pub fn run(
        stop: Receiver<()>,
        speech: Sender<SpeechCmd>,
        ev: Sender<Ev>,
        ctx: eframe::egui::Context,
    ) -> Result<(), String> {
        let blocked = "Call sound is blocked: allow Halo in System Settings > Privacy & Security > Screen & System Audio Recording, then restart Halo";
        // Without Screen Recording permission this call can wait forever.
        let (ctx_tx, ctx_rx) = channel();
        std::thread::spawn(move || {
            let _ = ctx_tx.send(SCShareableContent::get().map_err(|_| ()));
        });
        let content = match ctx_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(c)) => c,
            _ => return Err(blocked.to_string()),
        };
        let display = content
            .displays()
            .into_iter()
            .next()
            .ok_or_else(|| blocked.to_string())?;
        let filter = SCContentFilter::create()
            .with_display(&display)
            .with_excluding_windows(&[])
            .build()
            .map_err(|e| format!("Couldn't listen to the call audio: {e}"))?;
        let rate = pick_rate(CAPTURE_RATE, 48_000);
        let config = SCStreamConfiguration::new()
            .with_width(64)
            .with_height(36)
            .with_captures_audio(true)
            .with_sample_rate(rate as i32)
            .with_channel_count(1)
            .with_excludes_current_process_audio(true);
        let last = Arc::new(AtomicU64::new(now_ms()));
        let mut stream = SCStream::new(&filter, &config)
            .map_err(|e| format!("Couldn't listen to the call audio: {e}"))?;
        stream
            .add_output_handler(
                AudioOut {
                    speech,
                    chunker: Mutex::new(Chunker::new(rate, CHUNK_MS)),
                    last: last.clone(),
                },
                SCStreamOutputType::Audio,
            )
            .map_err(|e| format!("Couldn't listen to the call audio: {e}"))?;
        let _ = stream.add_output_handler(Ignore, SCStreamOutputType::Screen);
        stream
            .start_capture()
            .map_err(|_| blocked.to_string())?;
        let _ = ev.send(Ev::System(Ok(())));
        ctx.request_repaint();

        // "No audio chunks during session": checked every 10 s, quiet > 15 s.
        let mut reported = false;
        loop {
            match stop.recv_timeout(SYSTEM_HEALTH_EVERY) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => break,
            }
            let quiet = now_ms().saturating_sub(last.load(Ordering::Relaxed))
                > SYSTEM_STALL_AFTER.as_millis() as u64;
            if quiet && !reported {
                reported = true;
                stall(&ev, &ctx, Speaker::Them, Some("No call sound for 15 seconds"));
            } else if !quiet && reported {
                reported = false;
                stall(&ev, &ctx, Speaker::Them, None);
            }
        }
        let _ = stream.stop_capture();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_size_is_rate_times_duration() {
        let mut c = Chunker::new(48_000, 50);
        let out = c.push(&vec![0.0; 4_800]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].len(), 2_400);
    }

    #[test]
    fn overflow_beyond_ten_seconds_is_dropped() {
        let mut c = Chunker::new(8_000, 5_000);
        // 5 s chunks: nothing comes out until 40_000 frames are buffered.
        assert!(c.push(&vec![0.0; 30_000]).is_empty());
        // 30_000 + 60_000 > 80_000 (10 s) -> dropped.
        assert!(c.push(&vec![0.0; 60_000]).is_empty());
        assert_eq!(c.dropped, 60_000);
    }

    #[test]
    fn rates_outside_the_list_keep_the_device_rate() {
        assert_eq!(pick_rate(48_000, 44_100), 48_000);
        assert_eq!(pick_rate(12_345, 44_100), 44_100);
    }
}
