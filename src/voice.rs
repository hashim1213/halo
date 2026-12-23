//! Voice commands: a sentence of the user's that starts with "Halo" is a
//! request ("Halo, move my three o'clock to tomorrow"). Only the user's own
//! microphone counts, and only with the wake word, so ordinary talk on a
//! call never sets anything off.

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// Nothing for Halo.
    Nothing,
    /// "Halo" on its own: the request is in the next phrase.
    Wake,
    /// "Halo, stop": end what the assistant is doing.
    Stop,
    /// A request.
    Command(String),
}

/// Words that are "Halo" as speech recognition writes it. Plain "hello" is
/// left out (people say it all the time); "hey hello" counts.
fn is_wake(words: &[&str], i: usize) -> Option<usize> {
    let w = |k: usize| words.get(k).copied().unwrap_or("");
    let halo = |s: &str| matches!(s, "halo" | "hallo" | "haloe" | "halow" | "heylo");
    if halo(w(i)) {
        return Some(i + 1);
    }
    // "Hey Halo" often comes out as "hey hello": accept that, but not
    // "hi, hello", which people say on calls.
    let lead = matches!(w(i), "hey" | "hi" | "ok" | "okay" | "yo");
    let hello_lead = matches!(w(i), "hey" | "ok" | "okay");
    if (lead && halo(w(i + 1))) || (hello_lead && w(i + 1) == "hello") {
        return Some(i + 2);
    }
    None
}

/// Lowercase words with their byte ranges in the original line.
fn tokens(line: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        let part = c.is_alphanumeric() || c == '\'';
        match (part, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((line[s..i].to_lowercase(), s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((line[s..].to_lowercase(), s, line.len()));
    }
    out
}

/// What a line the user said means for Halo. The wake word must start a
/// sentence (the line, or after . ! ?), so "the halo effect" doesn't count.
pub fn parse(line: &str) -> Heard {
    let toks = tokens(line);
    let words: Vec<&str> = toks.iter().map(|t| t.0.as_str()).collect();
    for i in 0..toks.len() {
        let starts_sentence = i == 0 || {
            let between = &line[toks[i - 1].2..toks[i].1];
            between.contains(['.', '!', '?'])
        };
        if !starts_sentence {
            continue;
        }
        let Some(next) = is_wake(&words, i) else { continue };
        if next >= toks.len() {
            return Heard::Wake;
        }
        let rest = line[toks[next].1..].trim().trim_end_matches(['.', '!']).trim().to_string();
        let rest_words: Vec<&str> = words[next..].to_vec();
        if rest_words.len() <= 2
            && rest_words.iter().any(|w| matches!(*w, "stop" | "cancel" | "nevermind"))
            || rest_words == ["never", "mind"]
        {
            return Heard::Stop;
        }
        let mut c = rest.chars();
        let rest = match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => rest,
        };
        return Heard::Command(rest);
    }
    Heard::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(parse("Halo, open my calendar."), Heard::Command("Open my calendar".into()));
        assert_eq!(parse("Hey Halo what's next today?"), Heard::Command("What's next today?".into()));
        assert_eq!(parse("OK, Halo, email Sam the deck."), Heard::Command("Email Sam the deck".into()));
        assert_eq!(parse("Right. Halo, move standup to 10."), Heard::Command("Move standup to 10".into()));
        // How whisper writes "Okay Halo" in some accents.
        assert_eq!(parse("Okay, hello, open my calendar."), Heard::Command("Open my calendar".into()));
        assert_eq!(parse("Hey hello, what's next?"), Heard::Command("What's next?".into()));
    }

    #[test]
    fn wake_and_stop() {
        assert_eq!(parse("Halo."), Heard::Wake);
        assert_eq!(parse("Hey, Halo?"), Heard::Wake);
        assert_eq!(parse("Halo, stop!"), Heard::Stop);
        assert_eq!(parse("Halo cancel that"), Heard::Stop);
    }

    #[test]
    fn ordinary_talk() {
        assert_eq!(parse("Hello everyone, thanks for joining."), Heard::Nothing);
        assert_eq!(parse("We saw a halo effect on sales."), Heard::Nothing);
        assert_eq!(parse("Let's open the calendar."), Heard::Nothing);
        assert_eq!(parse("Hi, hello, can you hear me?"), Heard::Nothing);
    }

}
