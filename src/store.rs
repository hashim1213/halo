//! Settings, the AI key (kept in the macOS Keychain) and saved meeting notes.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn app_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Halo")
    } else {
        home().join(".halo")
    }
}

pub fn notes_dir() -> PathBuf {
    home().join("Documents").join("Halo Meetings")
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    /// 0 = solid, 0.85 = very see-through
    pub see_through: f32,
    /// "calls", "always" or "manual"
    pub listen_mode: String,
    /// "english" or "any"
    pub language: String,
    pub model: String,
    pub use_screen: bool,
    /// Hidden from screen sharing and recordings ("Undetectable").
    pub undetectable: bool,
    /// Answer with the Claude Code app on this Mac (the person's subscription).
    pub use_claude_code: bool,
    /// The "Ask anything" intro was closed with its ✕.
    pub hide_intro: bool,
    /// Teleprompter text size.
    pub prompter_size: f32,
    /// Make the panel more solid when what's behind it makes text hard to read.
    pub auto_contrast: bool,
    /// A blue glow under the menu bar while listening, moving with the sound.
    pub glow: bool,
    /// Keep the window at the top middle of the screen, under the camera.
    pub pin_center: bool,
    /// The assistant may use (and change things in) connected accounts.
    pub act_accounts: bool,
    /// The assistant may see and control the screen and read files.
    pub control_computer: bool,
    /// Say "Halo, ..." to ask or act by voice.
    pub voice_commands: bool,
    /// Tell the people talking apart by their voices (and know yours).
    pub voices: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            see_through: 0.15,
            listen_mode: "calls".into(),
            language: "english".into(),
            model: crate::ai::DEFAULT_MODEL.into(),
            use_screen: true,
            undetectable: false,
            use_claude_code: true,
            hide_intro: false,
            prompter_size: 26.0,
            auto_contrast: true,
            glow: true,
            pin_center: false,
            act_accounts: false,
            control_computer: false,
            voice_commands: false,
            voices: true,
        }
    }
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(app_dir().join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(s: &Settings) {
    let dir = app_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(dir.join("settings.json"), text);
    }
}

const KEY_SERVICE: &str = "Halo AI key";
const KEY_ACCOUNT: &str = "halo";

pub fn load_key() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("security")
            .args(["find-generic-password", "-s", KEY_SERVICE, "-a", KEY_ACCOUNT, "-w"])
            .output()
            .ok()?;
        if out.status.success() {
            let k = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !k.is_empty() {
                return Some(k);
            }
        }
    }
    None
}

pub fn save_key(key: &str) {
    #[cfg(target_os = "macos")]
    {
        let key = key.trim();
        if key.is_empty() {
            let _ = std::process::Command::new("security")
                .args(["delete-generic-password", "-s", KEY_SERVICE, "-a", KEY_ACCOUNT])
                .output();
        } else {
            let _ = std::process::Command::new("security")
                .args([
                    "add-generic-password",
                    "-U",
                    "-s",
                    KEY_SERVICE,
                    "-a",
                    KEY_ACCOUNT,
                    "-w",
                    key,
                ])
                .output();
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = key;
}

/// The teleprompter script, kept between runs.
pub fn load_script() -> String {
    std::fs::read_to_string(app_dir().join("script.txt")).unwrap_or_default()
}

pub fn save_script(text: &str) {
    let dir = app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("script.txt"), text);
}

pub struct SavedMeeting {
    pub path: PathBuf,
    pub title: String,
    pub when: String,
    pub content: String,
}

pub fn save_meeting(file_stem: &str, content: &str) -> Result<PathBuf, String> {
    let dir = notes_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the notes folder: {e}"))?;
    let mut path = dir.join(format!("{file_stem}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{file_stem} ({n}).md"));
        n += 1;
    }
    std::fs::write(&path, content).map_err(|e| format!("Couldn't save the notes: {e}"))?;
    Ok(path)
}

/// The transcript of the session in progress, kept on disk as it grows so a
/// crash or forced quit doesn't lose it.
fn draft_path() -> PathBuf {
    app_dir().join("session-draft.md")
}

/// Save the running session. `key` identifies the session (its start time);
/// `file_stem` is the name it gets if recovered.
pub fn save_draft(key: &str, file_stem: &str, content: &str) {
    let dir = app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(".session-draft.tmp");
    if std::fs::write(&tmp, format!("{key}\n{file_stem}\n{content}")).is_ok() {
        let _ = std::fs::rename(&tmp, draft_path());
    }
}

/// Remove the draft once that session's notes are saved (a newer session's
/// draft is left alone).
pub fn clear_draft(key: &str) {
    let p = draft_path();
    if let Ok(text) = std::fs::read_to_string(&p) {
        if text.lines().next() == Some(key) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Move a session left behind by a crash or forced quit into the notes folder.
pub fn recover_draft() -> Option<PathBuf> {
    let p = draft_path();
    let text = std::fs::read_to_string(&p).ok()?;
    let mut parts = text.splitn(3, '\n');
    let (_key, file_stem, content) = (parts.next()?, parts.next()?, parts.next()?);
    let path = save_meeting(file_stem.trim(), content).ok()?;
    let _ = std::fs::remove_file(p);
    Some(path)
}

pub fn list_meetings() -> Vec<SavedMeeting> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(notes_dir()) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else { continue };
        let title = content
            .lines()
            .find_map(|l| l.strip_prefix("# "))
            .map(str::to_string)
            .unwrap_or_else(|| stem(&path));
        let when = content
            .lines()
            .find(|l| l.starts_with('_') && l.ends_with('_'))
            .map(|l| l.trim_matches('_').to_string())
            .unwrap_or_default();
        out.push(SavedMeeting {
            path,
            title,
            when,
            content,
        });
    }
    // Files are named with a sortable date first.
    out.sort_by(|a, b| stem(&b.path).cmp(&stem(&a.path)));
    out
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn safe_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut name = words.join(" ");
    if name.len() > 60 {
        name.truncate(60);
    }
    if name.is_empty() {
        "Meeting".into()
    } else {
        name
    }
}

pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}
