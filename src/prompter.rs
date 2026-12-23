//! Teleprompter: follows the person reading a script.
//!
//! Transcribed lines arrive a second or two after they're said, which is
//! too late to scroll by. So the reading position moves on at the reader's
//! own pace while the microphone hears them talking, and stops when they
//! stop. Each transcribed line is then matched against the script to put
//! the position right and to measure their speed again.

/// Reading speed until the reader's own is measured, in words a minute.
pub const DEFAULT_WPM: f32 = 140.0;
const MIN_WPM: f32 = 70.0;
const MAX_WPM: f32 = 230.0;
/// Never run further ahead of the last matched words than this much
/// talking, so going off script doesn't race through it. Counted from when
/// those words were said: their text arrives a few seconds later (a phrase
/// is up to 6 s, then 1-2 s to transcribe), and the reader keeps going.
const MAX_AHEAD_SECS: f32 = 11.0;
/// A correction this many words back is waited out (the text holds still
/// until the reader catches up) instead of scrolling back.
const HOLD_WORDS: f32 = 4.0;

pub struct Word {
    /// Lowercase letters and digits only, for matching.
    pub norm: String,
    /// Byte range in the script text.
    pub start: usize,
    pub end: usize,
}

/// Split a script into words, keeping where each one is in the text.
pub fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                push_word(&mut out, text, s, i);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        push_word(&mut out, text, s, text.len());
    }
    out
}

fn push_word(out: &mut Vec<Word>, text: &str, start: usize, end: usize) {
    let norm = norm(&text[start..end]);
    if !norm.is_empty() {
        out.push(Word { norm, start, end });
    }
}

pub fn norm(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether a heard word and a script word are the same, allowing for
/// small recognition slips ("Priya"/"Pria", "milestone"/"milestones").
fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (la, lb) = (a.chars().count(), b.chars().count());
    if la < 4 || lb < 4 {
        return false;
    }
    if la.abs_diff(lb) <= 2 && (a.starts_with(b) || b.starts_with(a)) {
        return true;
    }
    la.abs_diff(lb) <= 1 && edit_distance(a, b) <= 1
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Where in `script[from..to]` the heard words best fit: the index just past
/// the last script word matched, the number of words matched, and the score.
/// A local alignment, so extra or missed words on either side cost a little
/// but don't stop a match.
fn best_fit(script: &[Word], from: usize, to: usize, heard: &[String]) -> Option<(usize, usize, i32)> {
    const MATCH: i32 = 3;
    const MISS: i32 = -1;
    let window = &script[from..to];
    let (n, m) = (heard.len(), window.len());
    if n == 0 || m == 0 {
        return None;
    }
    // score and matched-count tables, (n+1) x (m+1)
    let mut score = vec![vec![0i32; m + 1]; n + 1];
    let mut hits = vec![vec![0usize; m + 1]; n + 1];
    let mut best = (0i32, 0usize, 0usize); // score, end index in window, hits
    for i in 1..=n {
        for j in 1..=m {
            let diag = if same(&heard[i - 1], &window[j - 1].norm) {
                (score[i - 1][j - 1] + MATCH, hits[i - 1][j - 1] + 1)
            } else {
                (score[i - 1][j - 1] + MISS, hits[i - 1][j - 1])
            };
            let up = (score[i - 1][j] + MISS, hits[i - 1][j]);
            let left = (score[i][j - 1] + MISS, hits[i][j - 1]);
            let mut cell = diag;
            for c in [up, left] {
                if c.0 > cell.0 {
                    cell = c;
                }
            }
            if cell.0 <= 0 {
                cell = (0, 0);
            }
            score[i][j] = cell.0;
            hits[i][j] = cell.1;
            // Prefer the later end on ties: the reader moves forward.
            if cell.0 > best.0 || (cell.0 == best.0 && cell.0 > 0 && j > best.1) {
                best = (cell.0, j, cell.1);
            }
        }
    }
    (best.0 > 0).then_some((from + best.1, best.2, best.0))
}

pub struct Prompter {
    pub text: String,
    pub words: Vec<Word>,
    /// Reading position, in words from the start (fractional while moving).
    pub pos: f32,
    /// Where the last heard words matched the script.
    anchor: f32,
    /// `talk_total` when those words were said.
    anchor_talk: f32,
    /// Where the reader is thought to be; `pos` follows it, except that it
    /// holds still rather than go back a little.
    target: f32,
    pub wpm: f32,
    /// Whether the reader's speed has been measured yet.
    pub measured: bool,
    /// Following the reader (false: paused).
    pub following: bool,
    /// Script words that were heard (for the notes).
    pub covered: Vec<bool>,
    /// The microphone hears the reader right now.
    talking: bool,
    /// Total talking time so far, in seconds (only moves while talking).
    talk_total: f32,
    /// `talk_total` at the end of each phrase still being transcribed,
    /// oldest first: how far the reader has got since that phrase ended.
    phrase_marks: std::collections::VecDeque<f32>,
    /// Used during this listening session (so the notes mention it).
    pub used: bool,
}

impl Prompter {
    pub fn new(text: String) -> Self {
        let words = words(&text);
        let n = words.len();
        Self {
            text,
            words,
            pos: 0.0,
            anchor: 0.0,
            anchor_talk: 0.0,
            target: 0.0,
            wpm: DEFAULT_WPM,
            measured: false,
            following: true,
            covered: vec![false; n],
            talking: false,
            talk_total: 0.0,
            phrase_marks: std::collections::VecDeque::new(),
            used: false,
        }
    }

    pub fn set_text(&mut self, text: String) {
        let (wpm, measured) = (self.wpm, self.measured);
        *self = Self::new(text);
        self.wpm = wpm;
        self.measured = measured;
    }

    pub fn finished(&self) -> bool {
        !self.words.is_empty() && self.pos >= self.words.len() as f32
    }

    /// Back to the top of the script.
    pub fn restart(&mut self) {
        self.jump(0);
        self.covered.iter_mut().for_each(|c| *c = false);
    }

    /// Move the reading position to a word (clicked, or moved by hand).
    pub fn jump(&mut self, word: usize) {
        let w = word.min(self.words.len()) as f32;
        self.pos = w;
        self.target = w;
        self.anchor = w;
        self.anchor_talk = self.talk_total;
    }

    pub fn nudge(&mut self, words: i32) {
        let w = (self.pos.round() as i32 + words).max(0) as usize;
        self.jump(w);
    }

    /// The microphone started or stopped hearing the reader.
    pub fn on_voice(&mut self, talking: bool) {
        self.talking = talking;
    }

    /// The reader finished a phrase; its text comes later.
    pub fn on_phrase_end(&mut self) {
        self.phrase_marks.push_back(self.talk_total);
        // Phrases are always answered in order; don't grow without bound if
        // answers were missed.
        while self.phrase_marks.len() > 50 {
            self.phrase_marks.pop_front();
        }
    }

    /// Time passes: move on at the reader's pace while they talk.
    pub fn tick(&mut self, dt: f32) {
        if !self.talking {
            return;
        }
        self.talk_total += dt;
        if !self.following || self.words.is_empty() {
            return;
        }
        let ahead = (self.talk_total - self.anchor_talk).min(MAX_AHEAD_SECS);
        let limit = self.anchor + self.wpm / 60.0 * ahead;
        let end = self.words.len() as f32;
        self.target = (self.target + self.wpm / 60.0 * dt).min(limit).min(end);
        self.pos = self.pos.max(self.target);
    }

    /// A phrase the reader said was transcribed (`secs`: how long it took
    /// to say; `line`: None when nothing was recognised): find it in the
    /// script.
    pub fn on_phrase_done(&mut self, secs: f32, line: Option<&str>) {
        let mark = self.phrase_marks.pop_front().unwrap_or(self.talk_total);
        // Talking time since this phrase ended: words said after it.
        let since_secs = (self.talk_total - mark).max(0.0);
        let Some(line) = line else { return };
        let heard: Vec<String> = line.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
        if heard.is_empty() || self.words.is_empty() {
            return;
        }
        self.used = true;
        let n = self.words.len();
        let here = self.anchor.round() as usize;
        // First look near where the reader was; then anywhere, in case they
        // skipped ahead or went back a long way (needs a stronger match).
        let near = best_fit(&self.words, here.saturating_sub(30), (here + 60 + 3 * heard.len()).min(n), &heard);
        let need = |len: usize, strict: bool| -> i32 {
            let base = if strict { 4 } else { 2 };
            (len.min(base) as i32) * 3 - 1
        };
        let fit = match near {
            Some(f) if f.2 >= need(heard.len(), false) && f.1 >= 2.min(heard.len()) => Some(f),
            _ => best_fit(&self.words, 0, n, &heard)
                .filter(|f| f.2 >= need(heard.len(), true) && f.1 >= 3.min(heard.len())),
        };
        let Some((end, hits, _)) = fit else { return };

        // Mark what was read.
        let start = end.saturating_sub(heard.len() + 2);
        for c in &mut self.covered[start..end] {
            *c = true;
        }

        // Measure speed from this phrase: words said over time spent saying them.
        if secs > 1.0 && hits >= 4 {
            let sample = (heard.len() as f32 / secs * 60.0).clamp(MIN_WPM, MAX_WPM);
            self.wpm = if self.measured { self.wpm * 0.6 + sample * 0.4 } else { sample };
            self.measured = true;
        }

        // The phrase ended a moment ago; anything said since then is ahead of it.
        self.anchor = end as f32;
        self.anchor_talk = mark;
        let since = since_secs * self.wpm / 60.0;
        self.target = (self.anchor + since).min(n as f32);
        if self.target > self.pos || self.target < self.pos - HOLD_WORDS {
            self.pos = self.target;
        }
    }

    /// Byte offset in the text where the word at `pos` starts.
    pub fn word_start(&self, i: usize) -> usize {
        self.words.get(i).map(|w| w.start).unwrap_or(self.text.len())
    }

    /// The word whose text contains byte offset `at` (or the next one).
    pub fn word_at(&self, at: usize) -> usize {
        self.words.iter().position(|w| w.end > at).unwrap_or(self.words.len())
    }

    /// A short note on how the reading went, for the session's notes.
    pub fn summary(&self) -> Option<String> {
        if !self.used || self.words.is_empty() {
            return None;
        }
        let n = self.words.len();
        let read = self.covered.iter().filter(|c| **c).count();
        let pct = read * 100 / n;
        let mut md = format!(
            "## Teleprompter\nRead about {pct}% of the script ({read} of {n} words), at about {} words a minute.\n",
            self.wpm.round()
        );
        // Stretches of 6 or more words that weren't heard.
        let mut skipped = Vec::new();
        let mut i = 0;
        while i < n {
            if self.covered[i] {
                i += 1;
                continue;
            }
            let s = i;
            while i < n && !self.covered[i] {
                i += 1;
            }
            if i - s >= 6 {
                let text = &self.text[self.words[s].start..self.words[i - 1].end];
                let short: String = text.split_whitespace().take(14).collect::<Vec<_>>().join(" ");
                let more = if i - s > 14 { " …" } else { "" };
                skipped.push(format!("- \"{short}{more}\" ({} words)", i - s));
            }
        }
        if !skipped.is_empty() {
            md.push_str("\n**Parts not heard** (skipped, or said differently):\n");
            for s in skipped.iter().take(12) {
                md.push_str(s);
                md.push('\n');
            }
        }
        Some(md)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "Good morning everyone. Thanks for joining the quarterly review. \
        We finished the first two milestones, but the data migration is about a week behind. \
        Priya thinks we can still hit the March launch if we move two engineers from reporting. \
        The other thing is the budget. We have roughly forty two thousand dollars left.";

    fn talk(p: &mut Prompter, secs: f32) {
        p.on_voice(true);
        for _ in 0..(secs * 30.0) as usize {
            p.tick(1.0 / 30.0);
        }
    }

    fn say(p: &mut Prompter, line: &str, secs: f32) {
        talk(p, secs);
        p.on_phrase_end();
        p.on_voice(false);
        p.on_phrase_done(secs, Some(line));
    }

    #[test]
    fn catches_up_with_words_said_while_transcribing() {
        let mut p = Prompter::new(SCRIPT.into());
        p.wpm = 180.0;
        p.measured = true;
        // A phrase ends, the reader keeps going for 2 s before its text arrives.
        talk(&mut p, 3.0);
        p.on_phrase_end();
        talk(&mut p, 2.0);
        p.on_phrase_done(3.0, Some("Good morning everyone. Thanks for joining the quarterly review."));
        // 9 words matched, plus 2 s at 180 wpm = 6 words.
        assert_eq!(p.pos.round() as usize, 15);
    }

    #[test]
    fn follows_reading_in_order() {
        let mut p = Prompter::new(SCRIPT.into());
        say(&mut p, "Good morning everyone. Thanks for joining the quarterly review.", 4.0);
        assert_eq!(p.pos.round() as usize, 9);
        say(&mut p, "We finished the first two milestones, but the data migration is about a week behind.", 5.5);
        assert_eq!(p.pos.round() as usize, 24);
        assert!(p.measured);
    }

    #[test]
    fn tolerates_recognition_slips() {
        let mut p = Prompter::new(SCRIPT.into());
        p.jump(26);
        say(&mut p, "Pria thinks we can still hit the March lunch if we move to engineers from reporting.", 5.0);
        assert_eq!(p.pos.round() as usize, 40);
    }

    #[test]
    fn measures_speed() {
        let mut p = Prompter::new(SCRIPT.into());
        // 15 words in 4 seconds = 225 wpm.
        say(&mut p, "We finished the first two milestones, but the data migration is about a week behind.", 4.0);
        assert!(p.wpm > 200.0);
        let mut q = Prompter::new(SCRIPT.into());
        // 15 words in 8 seconds = 112.5 wpm.
        say(&mut q, "We finished the first two milestones, but the data migration is about a week behind.", 8.0);
        assert!((q.wpm - 112.5).abs() < 3.0, "{}", q.wpm);
    }

    #[test]
    fn skipping_ahead_is_found() {
        let mut p = Prompter::new(SCRIPT.into());
        say(&mut p, "The other thing is the budget.", 2.5);
        assert_eq!(p.pos.round() as usize, 46);
    }

    #[test]
    fn keeps_going_while_the_last_phrase_is_transcribed() {
        let mut p = Prompter::new(SCRIPT.into());
        p.wpm = 180.0;
        p.measured = true;
        say(&mut p, "Good morning everyone. Thanks for joining the quarterly review.", 3.0);
        // 9 more seconds of reading before the next text comes: 27 words on.
        talk(&mut p, 9.0);
        assert_eq!(p.pos.round() as usize, 36);
    }

    #[test]
    fn going_off_script_doesnt_race_ahead() {
        let mut p = Prompter::new(SCRIPT.into());
        p.wpm = 150.0;
        // 20 seconds of talking with no matching words.
        say(&mut p, "So anyway let me tell you a story about my weekend at the lake house", 20.0);
        assert!(p.pos <= 150.0 / 60.0 * MAX_AHEAD_SECS + 0.01, "{}", p.pos);
    }

    #[test]
    fn waits_instead_of_going_back_a_little() {
        let mut p = Prompter::new(SCRIPT.into());
        p.wpm = 180.0;
        p.measured = true;
        say(&mut p, "Good morning everyone. Thanks for joining the", 3.0);
        // Ran on to word 9; the words matched end at 7: hold at 9...
        assert_eq!(p.pos.round() as usize, 9);
        // ...and move again once the reader is past it.
        talk(&mut p, 1.0);
        assert_eq!(p.pos.round() as usize, 10);
    }

    #[test]
    fn stays_put_when_quiet() {
        let mut p = Prompter::new(SCRIPT.into());
        for _ in 0..300 {
            p.tick(1.0 / 30.0);
        }
        assert_eq!(p.pos, 0.0);
    }

    #[test]
    fn notes_list_skipped_parts() {
        let mut p = Prompter::new(SCRIPT.into());
        say(&mut p, "Good morning everyone. Thanks for joining the quarterly review.", 4.0);
        say(&mut p, "The other thing is the budget. We have roughly forty two thousand dollars left.", 5.0);
        let s = p.summary().unwrap();
        assert!(s.contains("Parts not heard"), "{s}");
        assert!(s.contains("We finished the first two milestones"), "{s}");
    }
}
