//! Telling voices apart, on this computer. Each spoken phrase gets a voice
//! print from two speaker-embedding models (3D-Speaker's CAM++ and
//! WeSpeaker's ResNet34, run with sherpa-onnx), whose likeness scores are
//! averaged; phrases with matching prints are the same person.
//!
//! - Your own voice is learned from your microphone over time and kept in
//!   `my-voice.json`, so someone else talking into the same mic (in the
//!   room) is told apart from you, and only you can give voice commands.
//! - Other voices (on the call or in the room) are grouped as they come into
//!   "Speaker 1", "Speaker 2"... for one session.
//! - A voice at the mic that matches someone on the call is the call coming
//!   out of the speakers (echo) and its line is dropped.

use crate::Speaker;
use sherpa_rs::speaker_id::{EmbeddingExtractor, ExtractorConfig};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

// Each model alone mixed up a different pair of test voices over
// phone-quality sound; together they told all of them apart.
const MODELS: [&str; 2] = [
    "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx",
    "wespeaker_en_voxceleb_resnet34_LM.onnx",
];
/// Stored with your voice print, which only fits the same models.
const PRINT_KIND: &str = "campplus+resnet34";
const MODEL_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/";

/// Prints at least this alike are the same person. Measured on phone-quality
/// test conversations (both models averaged): one voice scored 0.73-0.89
/// with itself, different voices up to 0.61 (a short first phrase), mostly
/// under 0.5. Set high: one person split in two is mended by MERGE once
/// their prints settle, two people taken for one are not.
const SAME: f32 = 0.66;
/// Two people whose prints have grown this alike were one person heard
/// twice: they are merged, and their earlier lines relabelled.
const MERGE: f32 = 0.72;
/// A mic phrase less like your voice than this is someone else. Lower than
/// SAME so that you are not easily taken for someone else.
const NOT_ME: f32 = 0.42;
/// Your voice is learned from this many phrases before others are told apart.
const LEARN: u32 = 6;
/// Phrases with less talking than this (seconds, counting the pause that
/// ends a phrase, 0.8 s) are too short to judge a voice by.
const MIN_SECS: f32 = 1.6;
/// How much of the past a voice print keeps (as a count of phrases).
const MEMORY: u32 = 40;

struct Person {
    print: Vec<f32>,
    n: u32,
    /// First heard on the call (not at the mic).
    call: bool,
}

pub struct Voices {
    on: bool,
    ex: Option<Vec<EmbeddingExtractor>>,
    loading: Option<Receiver<Result<Vec<EmbeddingExtractor>, String>>>,
    failed: bool,
    me: Vec<f32>,
    me_n: u32,
    others: Vec<Person>,
    last_call: Option<usize>,
    /// People merged since last asked: (was, now), numbered from 1.
    pub merged: Vec<(u8, u8)>,
}

fn profile_path() -> PathBuf {
    // Checks from the command line use their own file, not the real one.
    match std::env::var_os("HALO_VOICE_FILE") {
        Some(p) => PathBuf::from(p),
        None => crate::store::app_dir().join("my-voice.json"),
    }
}

impl Voices {
    pub fn new() -> Self {
        let (me, me_n) = load_profile().unwrap_or_default();
        Voices {
            on: false,
            ex: None,
            loading: None,
            failed: false,
            me,
            me_n,
            others: Vec::new(),
            last_call: None,
            merged: Vec::new(),
        }
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
        if on && self.ex.is_none() && self.loading.is_none() && !self.failed {
            let (tx, rx) = channel();
            self.loading = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(load());
            });
        }
    }

    /// A new session: the people of the last one are forgotten.
    pub fn new_session(&mut self) {
        self.others.clear();
        self.last_call = None;
    }

    /// Forget your own voice (it will be learned again).
    pub fn forget_me(&mut self) {
        self.me.clear();
        self.me_n = 0;
        let _ = std::fs::remove_file(profile_path());
        crate::dlog("voices: forgot your voice");
    }

    /// Whether the models are loaded (they download once, about 56 MB).
    fn ready(&mut self) -> bool {
        if let Some(rx) = &self.loading {
            if let Ok(r) = rx.try_recv() {
                self.loading = None;
                match r {
                    Ok(ex) => {
                        crate::dlog("voices: ready");
                        self.ex = Some(ex);
                    }
                    Err(e) => {
                        crate::dlog(format!("voices: unavailable: {e}"));
                        self.failed = true;
                    }
                }
            }
        }
        self.on && self.ex.is_some()
    }

    /// Wait (up to `secs`) for the model; for the command-line checks.
    pub fn wait_ready(&mut self, secs: u64) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        while !self.ready() && self.loading.is_some() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        self.ready()
    }

    /// Who said this phrase (16 kHz audio heard on `side`, with `talk`
    /// seconds of speech in it). None means the line is the call's own sound
    /// picked up by the mic, and is dropped.
    pub fn identify(&mut self, side: Speaker, samples: &[f32], talk: f32) -> Option<Speaker> {
        if !self.ready() {
            return Some(side);
        }
        let short = talk < MIN_SECS;
        if side == Speaker::You && short {
            return Some(Speaker::You);
        }
        let Some(print) = self.print(samples) else {
            return Some(match (side, self.last_call) {
                (Speaker::Them, Some(i)) => Speaker::Person(i as u8 + 1),
                _ => side,
            });
        };
        self.decide(side, print, short)
    }

    fn decide(&mut self, side: Speaker, print: Vec<f32>, short: bool) -> Option<Speaker> {
        if side == Speaker::You {
            let mine = if self.me_n == 0 { 1.0 } else { cos(&self.me, &print) };
            if self.me_n < LEARN {
                // Still learning: the mic's voice is taken to be yours, and
                // learned from when it agrees with what was heard so far.
                if mine >= SAME - 0.1 {
                    self.learn_me(&print);
                }
                return Some(Speaker::You);
            }
            if mine >= NOT_ME {
                if mine >= SAME {
                    self.learn_me(&print);
                }
                return Some(Speaker::You);
            }
            // Not you. Someone on the call, coming out of the speakers?
            if let Some((i, s)) = self.best(&print) {
                if s >= SAME && self.others[i].call {
                    crate::dlog(format!("voices: dropped a mic line that was Speaker {} on the call (echo)", i + 1));
                    return None;
                }
            }
            let i = self.assign(print, false, false);
            let i = self.merge_into(i);
            crate::dlog(format!("voices: someone else at the mic (you {mine:.2}) -> Speaker {}", i + 1));
            return Some(Speaker::Person(i as u8 + 1));
        }

        let i = self.assign(print, true, short);
        let i = self.merge_into(i);
        self.last_call = Some(i);
        Some(Speaker::Person(i as u8 + 1))
    }

    /// After person `i`'s print changed: fold anyone now alike into them
    /// (into the earlier of the two). Returns where `i` ended up.
    fn merge_into(&mut self, i: usize) -> usize {
        let mut i = i;
        loop {
            let alike = (0..self.others.len()).find(|&j| {
                j != i && !self.others[j].print.is_empty() && cos(&self.others[i].print, &self.others[j].print) >= MERGE
            });
            let Some(j) = alike else { return i };
            let (keep, gone) = if j < i { (j, i) } else { (i, j) };
            let g = std::mem::replace(&mut self.others[gone].print, Vec::new());
            let gn = self.others[gone].n;
            let gcall = self.others[gone].call;
            let k = &mut self.others[keep];
            for (a, b) in k.print.iter_mut().zip(&g) {
                *a = *a * k.n as f32 + b * gn as f32;
            }
            normalize(&mut k.print);
            k.n += gn;
            k.call |= gcall;
            self.others[gone].n = 0;
            if self.last_call == Some(gone) {
                self.last_call = Some(keep);
            }
            crate::dlog(format!("voices: Speaker {} is Speaker {}", gone + 1, keep + 1));
            self.merged.push((gone as u8 + 1, keep as u8 + 1));
            i = keep;
        }
    }

    /// The person this print belongs to, or a new one.
    fn assign(&mut self, print: Vec<f32>, call: bool, short: bool) -> usize {
        let best = self.best(&print);
        if let Some((i, s)) = best {
            if s >= SAME {
                let p = &mut self.others[i];
                if !short {
                    blend(&mut p.print, p.n, &print);
                    p.n += 1;
                }
                return i;
            }
        }
        // A short phrase on the call ("Sure.") is too little to tell a new
        // voice: it goes with the likeliest one heard.
        if short && call {
            if let Some(i) = best.map(|b| b.0).or(self.last_call) {
                return i;
            }
        }
        if self.others.len() >= 250 {
            return best.map(|b| b.0).unwrap_or(0);
        }
        self.others.push(Person { print, n: 1, call });
        self.others.len() - 1
    }

    fn best(&self, print: &[f32]) -> Option<(usize, f32)> {
        if std::env::var_os("HALO_VOICE_DEBUG").is_some() {
            let all: Vec<String> = self.others.iter().map(|p| format!("{:.2}", cos(&p.print, print))).collect();
            // (a merged person shows 0.00)
            eprintln!("  [likeness to speakers 1..: {}]", all.join(" "));
        }
        self.others
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.print.is_empty())
            .map(|(i, p)| (i, cos(&p.print, print)))
            // On a tie, the earlier person.
            .fold(None, |best: Option<(usize, f32)>, x| match best {
                Some(b) if b.1 >= x.1 => Some(b),
                _ => Some(x),
            })
    }

    fn learn_me(&mut self, print: &[f32]) {
        if self.me_n == 0 {
            self.me = print.to_vec();
        } else {
            blend(&mut self.me, self.me_n, print);
        }
        self.me_n += 1;
        if self.me_n == LEARN {
            crate::dlog("voices: learned your voice");
        }
        save_profile(&self.me, self.me_n);
    }

    /// Each model's print, each of length 1, end to end (so the likeness
    /// of two is the average of the models' likenesses).
    fn print(&mut self, samples: &[f32]) -> Option<Vec<f32>> {
        let mut all = Vec::new();
        for ex in self.ex.as_mut()? {
            match ex.compute_speaker_embedding(samples.to_vec(), crate::speech::TARGET_RATE) {
                Ok(mut v) => {
                    normalize(&mut v);
                    all.extend(v);
                }
                Err(e) => {
                    crate::dlog(format!("voices: {e}"));
                    return None;
                }
            }
        }
        normalize(&mut all);
        Some(all)
    }
}

/// Mix a new print into a running one, which weighs `n` past phrases (up to
/// MEMORY, so a voice print follows slow changes like a cold or a new mic).
fn blend(into: &mut [f32], n: u32, add: &[f32]) {
    let w = n.min(MEMORY) as f32;
    for (a, b) in into.iter_mut().zip(add) {
        *a = *a * w + b;
    }
    normalize(into);
}

fn normalize(v: &mut [f32]) {
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len > 0.0 {
        v.iter_mut().for_each(|x| *x /= len);
    }
}

/// Likeness of two voice prints (both of length 1): 1 is the same.
pub fn cos(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn load_profile() -> Option<(Vec<f32>, u32)> {
    let text = std::fs::read_to_string(profile_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    if v["model"].as_str() != Some(PRINT_KIND) {
        return None;
    }
    let print: Vec<f32> = v["print"].as_array()?.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect();
    let n = v["phrases"].as_u64()? as u32;
    (!print.is_empty()).then_some((print, n))
}

fn save_profile(print: &[f32], n: u32) {
    let v = serde_json::json!({ "model": PRINT_KIND, "phrases": n, "print": print });
    let _ = std::fs::write(profile_path(), v.to_string());
}

fn load() -> Result<Vec<EmbeddingExtractor>, String> {
    let mut all = Vec::new();
    for m in MODELS {
        let path = crate::speech::models_dir().join(m);
        if !path.exists() {
            download(m, &path)?;
        }
        let ex = EmbeddingExtractor::new(ExtractorConfig {
            model: path.to_string_lossy().into_owned(),
            num_threads: Some(2),
            ..Default::default()
        })
        .map_err(|e| format!("{e}"))?;
        all.push(ex);
    }
    Ok(all)
}

fn download(model: &str, dest: &std::path::Path) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{e}"))?;
    }
    crate::dlog("voices: downloading the voice model");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = agent
        .get(&format!("{MODEL_URL}{model}"))
        .call()
        .map_err(|e| format!("couldn't download the voice model: {e}"))?;
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| format!("{e}"))?;
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| format!("{e}"))?;
        got += n as u64;
    }
    drop(out);
    if got < 1_000_000 {
        let _ = std::fs::remove_file(&part);
        return Err("the voice model download was incomplete".into());
    }
    std::fs::rename(&part, dest).map_err(|e| format!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up voice print: voice `who`, varied a little by `take`.
    fn voice(who: usize, take: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; 64];
        v[who] = 1.0;
        v[32 + take % 32] = 0.35;
        normalize(&mut v);
        v
    }

    fn fresh() -> Voices {
        std::env::set_var("HALO_VOICE_FILE", std::env::temp_dir().join("halo-voice-test.json"));
        let mut v = Voices::new();
        v.me.clear();
        v.me_n = 0;
        v
    }

    #[test]
    fn people_on_a_call() {
        let mut v = fresh();
        let said: Vec<_> = [0, 1, 0, 2, 1, 0]
            .iter()
            .enumerate()
            .map(|(k, &w)| v.decide(Speaker::Them, voice(w, k), false))
            .collect();
        let p = |n| Some(Speaker::Person(n));
        assert_eq!(said, vec![p(1), p(2), p(1), p(3), p(2), p(1)]);
        // A short reply goes to the likeliest voice, never a new one.
        assert_eq!(v.decide(Speaker::Them, voice(1, 9), true), p(2));
        assert!(v.decide(Speaker::Them, voice(9, 1), true).is_some());
        assert_eq!(v.others.len(), 3);
    }

    #[test]
    fn your_voice_and_someone_else_at_the_mic() {
        let mut v = fresh();
        for k in 0..LEARN as usize {
            assert_eq!(v.decide(Speaker::You, voice(5, k), false), Some(Speaker::You));
        }
        assert_eq!(v.me_n, LEARN);
        assert_eq!(v.decide(Speaker::You, voice(5, 20), false), Some(Speaker::You));
        assert_eq!(v.decide(Speaker::You, voice(6, 1), false), Some(Speaker::Person(1)));
        assert_eq!(v.decide(Speaker::You, voice(6, 2), false), Some(Speaker::Person(1)));
        // Someone on the call heard through the mic is dropped (echo).
        assert_eq!(v.decide(Speaker::Them, voice(7, 1), false), Some(Speaker::Person(2)));
        assert_eq!(v.decide(Speaker::You, voice(7, 3), false), None);
        let _ = std::fs::remove_file(profile_path());
    }

    #[test]
    fn one_person_split_in_two_is_merged() {
        let mut v = fresh();
        // Two prints of one voice that first look different...
        let mut a = voice(3, 0);
        a[40] = 0.8;
        normalize(&mut a);
        let mut b = voice(3, 0);
        b[50] = 0.8;
        normalize(&mut b);
        assert!(cos(&a, &b) < SAME);
        assert_eq!(v.decide(Speaker::Them, a, false), Some(Speaker::Person(1)));
        assert_eq!(v.decide(Speaker::Them, b, false), Some(Speaker::Person(2)));
        // ...until clear phrases of that voice pull both together.
        let mut last = None;
        for k in 0..6 {
            last = v.decide(Speaker::Them, voice(3, k), false);
        }
        assert_eq!(last, Some(Speaker::Person(1)));
        assert_eq!(v.merged, vec![(2, 1)]);
    }
}
