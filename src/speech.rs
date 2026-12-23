//! Turning speech into text on this computer with a Whisper model.
//! The model is downloaded once into the app's data folder.

use crate::{Ev, Speaker};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;


// Speech segmentation. Cutting a phrase after 300 ms of quiet is too
// soon: people pause that long mid-sentence, so sentences
// came out in fragments and words at the cuts were lost. A phrase now ends
// after 800 ms of quiet; a segment is still processed at the latest 20 s
// after speech starts.
const FRAME_MS: f32 = 30.0;
const PRE_SPEECH_PAD_MS: f32 = 400.0;
const REDEMPTION_MS: f32 = 800.0;
const MAX_SEGMENT_MS: f32 = 20_000.0;
const MIN_SPEECH_MS: f32 = 300.0;
pub const TARGET_RATE: u32 = 16_000;

/// A spoken phrase waiting to be transcribed: who, the audio (16 kHz), and
/// how long the speaker was heard as talking for it, in seconds.
type Phrase = (Speaker, Vec<f32>, f32);

pub struct AudioChunk {
    pub speaker: Speaker,
    pub rate: u32,
    /// Mono samples in -1..1
    pub data: Vec<f32>,
}

pub enum SpeechCmd {
    Audio(AudioChunk),
    /// Finish whatever is being said right now (listening stopped).
    Flush,
    /// Cut your own speech into short phrases (for the teleprompter, which
    /// needs to hear where you are every few seconds) or back to normal.
    QuickYou(bool),
    /// Tell voices apart (speakers.rs) or not.
    Voices(bool),
    /// A new session started: forget the last one's people.
    NewSession,
    /// Forget the learned voice of the person using Halo.
    ForgetMe,
    Quit,
}

#[derive(Clone, PartialEq, Debug)]
pub enum EngineState {
    Off,
    Downloading(f32),
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Language {
    English,
    Any,
}

/// The accurate model, for English and other languages alike.
const BEST_MODEL: &str = "ggml-large-v3-turbo-q5_0.bin";

impl Language {
    /// The small model used until the accurate one is downloaded.
    fn file(self) -> &'static str {
        match self {
            Language::English => "ggml-base.en.bin",
            Language::Any => "ggml-base.bin",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Any => "auto",
        }
    }
}

pub fn spawn(lang: Language, ev: Sender<Ev>, ctx: eframe::egui::Context) -> Sender<SpeechCmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || run(lang, rx, ev, ctx));
    tx
}

fn notify(ev: &Sender<Ev>, ctx: &eframe::egui::Context, e: Ev) {
    let _ = ev.send(e);
    ctx.request_repaint();
}

fn run(lang: Language, rx: Receiver<SpeechCmd>, ev: Sender<Ev>, ctx: eframe::egui::Context) {
    whisper_rs::install_logging_hooks();

    // Download / load the model in the background so audio keeps being cut
    // into phrases meanwhile.
    // The accurate model is used when it's there. Until it is, the small
    // one runs while the accurate one downloads, then takes over.
    let (model_tx, model_rx) = channel();
    {
        let ev = ev.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let best = models_dir().join(BEST_MODEL);
            if best.exists() {
                let _ = model_tx.send(load_model(&best, &ev, &ctx));
                return;
            }
            let small = models_dir().join(lang.file());
            let have_small = small.exists();
            if have_small {
                let _ = model_tx.send(load_model(&small, &ev, &ctx));
            }
            let quiet = have_small; // don't show download progress over a working engine
            match prepare_model(BEST_MODEL, quiet, &ev, &ctx) {
                Ok(w) => {
                    let _ = model_tx.send(Ok(w));
                }
                Err(e) if !have_small => {
                    // Fall back to the small model if the big one can't be had.
                    crate::dlog(format!("accurate speech model unavailable: {e}"));
                    let _ = model_tx.send(prepare_model(lang.file(), false, &ev, &ctx));
                }
                Err(e) => crate::dlog(format!("accurate speech model unavailable: {e}")),
            }
        });
    }

    // Transcribing takes a second or two a phrase, so it runs on a thread
    // of its own: this one keeps cutting the sound into phrases and telling
    // the app who is talking right now (the teleprompter scrolls by that).
    let (work_tx, work_rx) = channel();
    {
        let ev = ev.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || transcriber(lang, model_rx, work_rx, ev, ctx));
    }
    let mut segs = [Segmenter::new(Speaker::You), Segmenter::new(Speaker::Them)];
    let mut queue: VecDeque<Phrase> = VecDeque::new();
    let mut voice = [false, false];

    loop {
        let first = rx.recv_timeout(Duration::from_millis(30));
        let mut msgs = Vec::new();
        match first {
            Ok(m) => msgs.push(m),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                SpeechCmd::Audio(chunk) => {
                    let i = if chunk.speaker == Speaker::You { 0 } else { 1 };
                    segs[i].feed(&chunk, &mut queue);
                }
                SpeechCmd::Flush => {
                    for s in &mut segs {
                        s.flush(&mut queue);
                    }
                    for p in queue.drain(..) {
                        let _ = work_tx.send(Work::Phrase(p));
                    }
                    let _ = work_tx.send(Work::Drain);
                }
                SpeechCmd::QuickYou(on) => segs[0].quick = on,
                SpeechCmd::Voices(on) => {
                    let _ = work_tx.send(Work::Voices(on));
                }
                SpeechCmd::NewSession => {
                    let _ = work_tx.send(Work::NewSession);
                }
                SpeechCmd::ForgetMe => {
                    let _ = work_tx.send(Work::ForgetMe);
                }
                SpeechCmd::Quit => return,
            }
        }
        // Tell the app when each phrase ends, so the teleprompter knows how
        // far the reader has got since then.
        for (i, sp) in [(0usize, Speaker::You), (1, Speaker::Them)] {
            for _ in segs[i].ended.drain(..) {
                notify(&ev, &ctx, Ev::PhraseEnd(sp));
            }
        }
        for p in queue.drain(..) {
            let _ = work_tx.send(Work::Phrase(p));
        }
        // "Currently talking..." per side (voice activity).
        for (i, sp) in [(0usize, Speaker::You), (1, Speaker::Them)] {
            if segs[i].in_speech != voice[i] {
                voice[i] = segs[i].in_speech;
                notify(&ev, &ctx, Ev::Voice(sp, voice[i]));
            }
        }
    }
}

/// What the transcribing thread is given, in order.
enum Work {
    Phrase(Phrase),
    /// Everything before this was flushed: say Ev::Drained once it's done,
    /// so a finished session gets its last words.
    Drain,
    Voices(bool),
    NewSession,
    ForgetMe,
}

fn transcriber(
    lang: Language,
    model_rx: Receiver<Result<whisper_rs::WhisperContext, String>>,
    rx: Receiver<Work>,
    ev: Sender<Ev>,
    ctx: eframe::egui::Context,
) {
    let mut model: Option<whisper_rs::WhisperState> = None;
    let mut _ctx_keep: Option<whisper_rs::WhisperContext> = None;
    let mut failed = false;
    let mut todo: VecDeque<Work> = VecDeque::new();
    let mut last_pending = 0usize;
    // What each side said last, given to the model as context.
    let mut prev: [String; 2] = [String::new(), String::new()];
    let mut voices = crate::speakers::Voices::new();
    let phrases = |todo: &VecDeque<Work>| todo.iter().filter(|w| matches!(w, Work::Phrase(_))).count();

    loop {
        let wait = if todo.is_empty() || model.is_none() { 60 } else { 0 };
        match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(w) => todo.push_back(w),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(w) = rx.try_recv() {
            todo.push_back(w);
        }
        // Settings take effect at once; the rest waits its turn.
        todo.retain(|w| match w {
            Work::Voices(on) => {
                voices.set_on(*on);
                false
            }
            Work::ForgetMe => {
                voices.forget_me();
                false
            }
            _ => true,
        });
        // Don't let a backlog grow without bound while the model downloads.
        while phrases(&todo) > 80 {
            let Some(i) = todo.iter().position(|w| matches!(w, Work::Phrase(_))) else { break };
            if let Some(Work::Phrase((sp, _, secs))) = todo.remove(i) {
                notify(&ev, &ctx, Ev::PhraseDone(sp, secs, None));
            }
        }

        if !failed {
            if let Ok(res) = model_rx.try_recv() {
                match res {
                    Ok(wctx) => match wctx.create_state() {
                        Ok(state) => {
                            if model.is_some() {
                                crate::dlog("switched to the accurate speech model");
                            }
                            model = Some(state);
                            skip_gpu_teardown();
                            _ctx_keep = Some(wctx);
                            notify(&ev, &ctx, Ev::Engine(EngineState::Ready));
                        }
                        Err(e) if model.is_none() => {
                            failed = true;
                            notify(&ev, &ctx, Ev::Engine(EngineState::Failed(format!("{e}"))));
                        }
                        Err(e) => crate::dlog(format!("couldn't switch speech model: {e}")),
                    },
                    Err(e) if model.is_none() => {
                        failed = true;
                        notify(&ev, &ctx, Ev::Engine(EngineState::Failed(e)));
                    }
                    Err(e) => crate::dlog(format!("couldn't switch speech model: {e}")),
                }
            }
        }

        // Until a model is ready, phrases wait (or, if none can be had, are
        // let go so a finished session can still be saved).
        let can_work = model.is_some() || failed;
        let next = match todo.front() {
            Some(Work::Phrase(_)) if !can_work => None,
            _ => todo.pop_front(),
        };
        match next {
            Some(Work::Phrase((speaker, samples, secs))) => {
                let text = match model.as_mut() {
                    Some(state) => {
                        let i = if speaker == Speaker::You { 0 } else { 1 };
                        let t = transcribe(state, &samples, lang, &prev[i]);
                        if let Some(t) = &t {
                            prev[i] = t.clone();
                        }
                        t
                    }
                    None => None,
                };
                notify(&ev, &ctx, Ev::PhraseDone(speaker, secs, text.clone()));
                if let Some(text) = text {
                    if let Some(who) = voices.identify(speaker, &samples, secs) {
                        for (was, now) in voices.merged.drain(..) {
                            notify(&ev, &ctx, Ev::SameSpeaker(was, now));
                        }
                        notify(&ev, &ctx, Ev::Line(who, text));
                    }
                }
            }
            Some(Work::Drain) => notify(&ev, &ctx, Ev::Drained),
            Some(Work::NewSession) => voices.new_session(),
            Some(Work::Voices(_)) | Some(Work::ForgetMe) | None => {}
        }
        let pending = phrases(&todo);
        if pending != last_pending {
            last_pending = pending;
            notify(&ev, &ctx, Ev::Pending(pending));
        }
    }
}

/// The GPU speech engine asserts while the process is being torn down, which
/// macOS reports as a crash every time Halo quits. Once it is loaded, leave
/// straight away at exit instead (runs before the engine's own cleanup).
fn skip_gpu_teardown() {
    extern "C" fn leave() {
        unsafe { libc::_exit(0) }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        libc::atexit(leave);
    });
}

pub fn models_dir() -> PathBuf {
    crate::store::app_dir().join("models")
}

/// Download `file` if needed, then load it. `quiet` keeps download progress
/// out of the engine status (when another model is already working).
fn prepare_model(
    file: &str,
    quiet: bool,
    ev: &Sender<Ev>,
    ctx: &eframe::egui::Context,
) -> Result<whisper_rs::WhisperContext, String> {
    let dir = models_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let path = dir.join(file);
    if !path.exists() {
        if quiet {
            let (sink, _) = channel();
            download(file, &path, &sink, ctx)?;
        } else {
            notify(ev, ctx, Ev::Engine(EngineState::Downloading(0.0)));
            download(file, &path, ev, ctx)?;
        }
    }
    if quiet {
        return whisper_rs::WhisperContext::new_with_params(
            &path,
            whisper_rs::WhisperContextParameters::default(),
        )
        .map_err(|e| format!("Couldn't start the speech engine: {e}"));
    }
    load_model(&path, ev, ctx)
}

fn load_model(
    path: &std::path::Path,
    ev: &Sender<Ev>,
    ctx: &eframe::egui::Context,
) -> Result<whisper_rs::WhisperContext, String> {
    notify(ev, ctx, Ev::Engine(EngineState::Loading));
    whisper_rs::WhisperContext::new_with_params(
        &path,
        whisper_rs::WhisperContextParameters::default(),
    )
    .map_err(|e| format!("Couldn't start the speech engine: {e}"))
}

fn download(
    file: &str,
    dest: &std::path::Path,
    ev: &Sender<Ev>,
    ctx: &eframe::egui::Context,
) -> Result<(), String> {
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file}");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("Couldn't download the speech engine (needs internet once): {e}"))?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| format!("{e}"))?;
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got: u64 = 0;
    let mut last_pct = -1i32;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| format!("{e}"))?;
        got += n as u64;
        if let Some(t) = total {
            let pct = ((got as f64 / t as f64) * 100.0) as i32;
            if pct != last_pct {
                last_pct = pct;
                notify(ev, ctx, Ev::Engine(EngineState::Downloading(pct as f32 / 100.0)));
            }
        }
    }
    out.flush().map_err(|e| format!("{e}"))?;
    drop(out);
    if got < 1_000_000 {
        return Err("The speech engine download was incomplete".into());
    }
    std::fs::rename(&part, dest).map_err(|e| format!("{e}"))?;
    Ok(())
}

fn transcribe(
    state: &mut whisper_rs::WhisperState,
    samples: &[f32],
    lang: Language,
    prev: &str,
) -> Option<String> {
    use whisper_rs::{FullParams, SamplingStrategy};
    let mut audio = samples.to_vec();
    // Bring quiet phrases up to a level whisper copes with.
    let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if peak > 0.0 && peak < 0.5 {
        let gain = (0.5 / peak).min(30.0);
        for x in &mut audio {
            *x *= gain;
        }
    }
    // Whisper is unreliable on very short clips; pad with silence.
    if audio.len() < 17_600 {
        audio.resize(17_600, 0.0);
    }
    let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    p.set_language(Some(lang.code()));
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_special(false);
    p.set_print_timestamps(false);
    p.set_no_context(true);
    // The speaker's last sentence helps with names, numbers and sentence
    // flow; keep it short so it can't be echoed back as new text.
    let prompt: String = {
        let chars: Vec<char> = prev.chars().collect();
        chars[chars.len().saturating_sub(200)..].iter().collect()
    };
    if !prompt.trim().is_empty() {
        p.set_initial_prompt(&prompt);
    }
    p.set_single_segment(true);
    p.set_suppress_blank(true);
    p.set_n_threads(
        std::thread::available_parallelism()
            .map(|n| n.get().min(6) as i32)
            .unwrap_or(4),
    );
    state.full(p, &audio).ok()?;

    let mut text = String::new();
    for seg in state.as_iter() {
        if seg.no_speech_probability() > 0.6 {
            continue;
        }
        if let Ok(t) = seg.to_str_lossy() {
            text.push_str(&t);
        }
    }
    clean(&text)
}

fn clean(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.starts_with('[') || t.starts_with('(') || t.starts_with('*') {
        return None;
    }
    if !t.chars().any(|c| c.is_alphanumeric()) {
        return None;
    }
    let lower = t.to_lowercase();
    for junk in ["thanks for watching", "subscribe to", "subtitles by", "♪"] {
        if lower.contains(junk) {
            return None;
        }
    }
    Some(t.to_string())
}

/// Cuts a stream of sound into spoken phrases using loudness.
struct Segmenter {
    speaker: Speaker,
    rate: u32,
    frame: Vec<f32>,
    pre: VecDeque<Vec<f32>>,
    buf: Vec<f32>,
    in_speech: bool,
    silence_ms: f32,
    speech_ms: f32,
    noise: f32,
    /// Shorter phrases: end after a brief pause, and at most every 6 s.
    quick: bool,
    /// Length of the quiet lead-in at the start of `buf`, in ms.
    pre_ms: f32,
    /// Speaking time of phrases queued since last asked.
    ended: Vec<f32>,
}

/// Quick phrases, for following a script.
const QUICK_REDEMPTION_MS: f32 = 450.0;
const QUICK_MAX_SEGMENT_MS: f32 = 6_000.0;
const QUICK_MIN_SEGMENT_MS: f32 = 3_000.0;
const QUICK_GAP_MS: f32 = 120.0;

impl Segmenter {
    fn new(speaker: Speaker) -> Self {
        Self {
            speaker,
            rate: 16_000,
            frame: Vec::new(),
            pre: VecDeque::new(),
            buf: Vec::new(),
            in_speech: false,
            silence_ms: 0.0,
            speech_ms: 0.0,
            noise: 0.001,
            quick: false,
            pre_ms: 0.0,
            ended: Vec::new(),
        }
    }

    fn feed(&mut self, chunk: &AudioChunk, out: &mut VecDeque<Phrase>) {
        if chunk.rate != self.rate {
            self.flush(out);
            self.rate = chunk.rate.max(8000);
            self.frame.clear();
            self.pre.clear();
        }
        let frame_len = (self.rate as f32 * FRAME_MS / 1000.0) as usize;
        for &s in &chunk.data {
            self.frame.push(s);
            if self.frame.len() >= frame_len {
                let f = std::mem::take(&mut self.frame);
                self.frame_done(f, out);
            }
        }
    }

    fn frame_done(&mut self, f: Vec<f32>, out: &mut VecDeque<Phrase>) {
        let rms = (f.iter().map(|x| x * x).sum::<f32>() / f.len().max(1) as f32).sqrt();
        // Built-in and headset mics can be quiet, so the bar for "you" is low;
        // whisper's own no-speech check drops anything that isn't words.
        let base = if self.speaker == Speaker::You { 0.0012 } else { 0.004 };
        let threshold = (self.noise * 3.0).max(base);
        let loud = rms > threshold;
        if !loud && !self.in_speech {
            // Track background noise slowly.
            self.noise = self.noise * 0.98 + rms * 0.02;
        }

        if self.in_speech {
            self.buf.extend_from_slice(&f);
            if loud {
                self.silence_ms = 0.0;
                self.speech_ms += FRAME_MS;
            } else {
                self.silence_ms += FRAME_MS;
            }
            let len_ms = self.buf.len() as f32 * 1000.0 / self.rate as f32;
            let (redemption, max) = if self.quick {
                (QUICK_REDEMPTION_MS, QUICK_MAX_SEGMENT_MS)
            } else {
                (REDEMPTION_MS, MAX_SEGMENT_MS)
            };
            // While following a reading, a phrase also ends at the first
            // gap between words after 3 s, so its text comes sooner and
            // words aren't cut in half.
            let word_gap = self.quick && len_ms >= QUICK_MIN_SEGMENT_MS && self.silence_ms >= QUICK_GAP_MS;
            if self.silence_ms >= redemption || len_ms >= max || word_gap {
                self.emit(out);
            }
        } else if loud {
            self.in_speech = true;
            self.silence_ms = 0.0;
            self.speech_ms = FRAME_MS;
            self.buf.clear();
            self.pre_ms = self.pre.len() as f32 * FRAME_MS;
            for p in self.pre.drain(..) {
                self.buf.extend_from_slice(&p);
            }
            self.buf.extend_from_slice(&f);
        } else {
            self.pre.push_back(f);
            while self.pre.len() as f32 * FRAME_MS > PRE_SPEECH_PAD_MS {
                self.pre.pop_front();
            }
        }
    }

    fn emit(&mut self, out: &mut VecDeque<Phrase>) {
        let buf = std::mem::take(&mut self.buf);
        if self.speech_ms >= MIN_SPEECH_MS {
            let len_ms = buf.len() as f32 * 1000.0 / self.rate as f32;
            // From the first loud moment to the end of the phrase, trailing
            // pause included: the same time the app sees as "talking".
            let secs = ((len_ms - self.pre_ms) / 1000.0).max(0.1);
            out.push_back((self.speaker, resample(&buf, self.rate, TARGET_RATE), secs));
            self.ended.push(secs);
        }
        self.in_speech = false;
        self.silence_ms = 0.0;
        self.speech_ms = 0.0;
    }

    fn flush(&mut self, out: &mut VecDeque<Phrase>) {
        if self.in_speech {
            self.emit(out);
        }
    }
}

fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = (input.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * ratio;
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(input.len() - 1);
            let frac = (pos - i0 as f64) as f32;
            input[i0] * (1.0 - frac) + input[i1] * frac
        })
        .collect()
}
