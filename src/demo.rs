//! What the assistant shows when no AI key is set: honest placeholders built
//! from the real transcript where possible.

use crate::Speaker;

#[allow(dead_code)]
pub const QUICK_ACTIONS: [&str; 4] = [
    "What should I say?",
    "Follow-up questions",
    "Recap so far",
    "Explain my screen",
];

/// A sample conversation, only used for the preview picture.
/// (0 = them, 1 = you, line)
/// Who: 1 is you, 0 and 2 are two other people.
pub const TRANSCRIPT: &[(u8, &str)] = &[
    (0, "Thanks for joining. Could you walk me through how your team handles onboarding today?"),
    (1, "Sure. Right now it's mostly a shared checklist and a couple of intro calls."),
    (0, "Got it. And how long does it usually take before a new hire is fully productive?"),
    (1, "Roughly six to eight weeks, depending on the role. I'll send over our checklist after this."),
    (2, "What would you say is the biggest bottleneck in that process?"),
    (1, "Probably finding the right documents. Things live in too many places."),
];

const NO_KEY: &str = "Add an AI key in Settings to get real, written answers here.";

pub fn sample_answer(question: &str, lines: &[(Speaker, String)]) -> String {
    let q = question.to_lowercase();
    let last_them = lines
        .iter()
        .rev()
        .find(|(s, _)| *s != Speaker::You)
        .map(|(_, t)| t.as_str());

    if q.contains("what should i say") {
        match last_them {
            Some(t) => format!(
                "## They just said\n\"{t}\"\n\n**Tips while you answer**\n\
                 - Answer the question directly first, then add one example\n\
                 - Keep it short; ask a clarifying question if unsure\n\n{NO_KEY}"
            ),
            None => format!(
                "## Suggested approach\n\
                 - Keep it short and confident\n\
                 - Ask a clarifying question if you're unsure what they mean\n\
                 - Start listening so suggestions can use the conversation\n\n{NO_KEY}"
            ),
        }
    } else if q.contains("follow-up") || q.contains("follow up") {
        format!(
            "## Questions you could ask next\n\
             - What does success look like for you in the next 90 days?\n\
             - Who else is involved in making this decision?\n\
             - What have you already tried, and what didn't work?\n\
             - Is there a timeline or deadline driving this?\n\n{NO_KEY}"
        )
    } else if q.contains("recap") || q.contains("summar") {
        if lines.is_empty() {
            "## Recap so far\nNothing has been said yet. Start listening, then ask for a recap."
                .to_string()
        } else {
            let mut s = String::from("## Recap so far\n");
            s.push_str(&simple_body(lines, "", &crate::Names::new()));
            s.push_str(&format!("\n\n{NO_KEY}"));
            s
        }
    } else if q.contains("screen") {
        format!(
            "## What's on your screen\n\
             Without an AI key the assistant can't look at your screen. With a key set and \
             \"Use screen\" ticked, it captures your screen and explains it here.\n\n{NO_KEY}"
        )
    } else {
        format!(
            "## No AI connected\n\
             Your question was saved here, but there's no AI to answer it yet. {NO_KEY}\n\n\
             **Works without a key**\n\
             - Listening and the live transcript\n\
             - Basic meeting notes when a call ends"
        )
    }
}

fn is_action(t: &str) -> bool {
    let l = t.to_lowercase();
    [
        "i'll ", "i will ", "we'll ", "we will ", "you'll ", "let's ", "next step", "follow up",
        "follow-up", "send ", "by monday", "by tuesday", "by wednesday", "by thursday",
        "by friday", "by tomorrow", "by next", "action item", "to do", "todo",
    ]
    .iter()
    .any(|k| l.contains(k))
}


fn simple_body(lines: &[(Speaker, String)], my_notes: &str, names: &crate::Names) -> String {
    let mut s = String::new();
    if !my_notes.trim().is_empty() {
        s.push_str("**Your notes**\n");
        for l in my_notes.lines().filter(|l| !l.trim().is_empty()) {
            s.push_str(&format!("- {}\n", l.trim().trim_start_matches("- ")));
        }
        s.push('\n');
    }
    let questions: Vec<_> = lines
        .iter()
        .filter(|(_, t)| t.trim_end().ends_with('?'))
        .take(8)
        .collect();
    if !questions.is_empty() {
        s.push_str("**Questions asked**\n");
        for (sp, t) in questions {
            s.push_str(&format!("- {}: {}\n", sp.label(names), t));
        }
        s.push('\n');
    }
    let actions: Vec<_> = lines.iter().filter(|(_, t)| is_action(t)).take(8).collect();
    s.push_str("**Possible action items**\n");
    if actions.is_empty() {
        s.push_str("- None spotted\n");
    } else {
        for (sp, t) in actions {
            s.push_str(&format!("- {}: {}\n", sp.label(names), t));
        }
    }
    s
}

/// Meeting notes without AI: title + simple extraction.
pub fn simple_notes(lines: &[(Speaker, String)], my_notes: &str, names: &crate::Names) -> String {
    let words: usize = lines.iter().map(|(_, t)| t.split_whitespace().count()).sum();
    let mine = lines.iter().filter(|(s, _)| *s == Speaker::You).count();
    let mut s = String::from("# Meeting notes\n## Summary\n");
    s.push_str(&format!(
        "Basic notes made without AI: {} things said (about {} words), {} by you and {} by others. \
         Add an AI key in Settings for a written summary, decisions and action items.\n\n",
        lines.len(),
        words,
        mine,
        lines.len() - mine
    ));
    s.push_str("## Highlights\n");
    s.push_str(&simple_body(lines, my_notes, names));
    s
}

/// A sample teleprompter script, for preview screenshots.
pub const SCRIPT: &str = "Good morning everyone, and thanks for joining the quarterly review.

We finished the first two milestones on time, but the data migration is about a week behind. Priya thinks we can still hit the March launch if we move two engineers over from the reporting team.

The other thing is the budget. We have roughly forty-two thousand dollars left, and the vendor quote for the new dashboard came in at thirty-eight.

So I'd like a decision by Friday on whether we sign that contract or push it to next quarter. Questions before we move on?";
