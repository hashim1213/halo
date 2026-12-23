#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod audio;
mod bundle;
mod calls;
mod computer;
mod contrast;
mod demo;
mod platform;
mod prompter;
mod speech;
mod store;
mod speakers;
mod voice;

use chrono::{DateTime, Local};
use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, Vec2,
};
use platform::Action;
use speech::{EngineState, Language, SpeechCmd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const APP_NAME: &str = "Halo";

// Window sizes.
const PANEL_W: f32 = 690.0;
const PANEL_H: f32 = 500.0;
const BAR_H: f32 = 50.0;
const GAP: f32 = 6.0;
const PAD: f32 = 4.0;
const PILL_W: f32 = 206.0;
const WIDTH: f32 = PANEL_W + 2.0 * PAD;
const FULL_HEIGHT: f32 = PAD + BAR_H + GAP + PANEL_H + PAD;
const TINY_W: f32 = PILL_W + 2.0 * PAD;
const TINY_H: f32 = BAR_H + 2.0 * PAD;
const TOP_OFFSET: f32 = 25.0;
/// The tab Halo tucks into at the top of the screen.
const DOCK_W: f32 = 104.0;

/// A window size and place asked for, until macOS has applied it.
#[derive(Clone, Copy)]
struct WantFrame {
    size: Vec2,
    pos: egui::Pos2,
    since: Instant,
    last_sent: Instant,
}

/// The tab's height for a menu bar of this height.
fn dock_height(bar_h: f32) -> f32 {
    (bar_h - 4.0).clamp(18.0, 30.0)
}
const MOVE_STEP: f32 = 80.0;
const SCROLL_STEP: f32 = 240.0;
const INACTIVITY: Duration = Duration::from_secs(600);
const INACTIVITY_COUNTDOWN: u64 = 40;
const COUNTDOWN_SHOWN_FROM: u64 = 10;

// The dark palette.
const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf0, 0xf0);
const MUTED: Color32 = Color32::from_rgb(0xaa, 0xa6, 0xa6);
const PRIMARY: Color32 = Color32::from_rgb(0x49, 0x7e, 0xe9);
const PRIMARY_HOVER: Color32 = Color32::from_rgb(0x5b, 0x8c, 0xf0);
const LIVE: Color32 = Color32::from_rgb(239, 68, 68);
const GOOD: Color32 = Color32::from_rgb(52, 211, 153);
const WARN: Color32 = Color32::from_rgb(251, 191, 36);
const ASK_TOP: Color32 = Color32::from_rgb(0x05, 0x44, 0xa9);
const ASK_BOTTOM: Color32 = Color32::from_rgb(0x02, 0x2c, 0x70);
const GREY_TOP: Color32 = Color32::from_rgb(0x2e, 0x30, 0x39);
const GREY_BOTTOM: Color32 = Color32::from_rgb(0x27, 0x2a, 0x31);

/// How solid the panels are (1.0 = solid). Changed by the See-through slider.
static OPACITY: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// How solid auto contrast currently makes the panels (eased toward what
/// the background needs).
static AUTO_FLOOR: AtomicU32 = AtomicU32::new(0);

fn opacity() -> f32 {
    f32::from_bits(OPACITY.load(Ordering::Relaxed)).max(f32::from_bits(AUTO_FLOOR.load(Ordering::Relaxed)))
}
fn set_see_through(t: f32) {
    OPACITY.store((1.0 - t.clamp(0.0, 0.9)).to_bits(), Ordering::Relaxed);
}
fn alpha(base: f32, floor: f32) -> u8 {
    (base * opacity().max(floor)).round() as u8
}
fn panel_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x29, 0x26, 0x26, alpha(248.0, 0.0))
}
fn card_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x33, 0x30, 0x30, alpha(245.0, 0.35))
}
fn muted_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(0x40, 0x3d, 0x3d, alpha(245.0, 0.45))
}
fn border() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, alpha(26.0, 0.6))
}
/// hsla(252, 10%, 10%, 0.8)
fn pill_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(24, 23, 28, alpha(204.0, 0.3))
}
fn pill_ring() -> Color32 {
    Color32::from_rgba_unmultiplied(207, 226, 255, alpha(61.0, 0.6))
}

fn main() -> eframe::Result<()> {
    // If the app ever closes unexpectedly, leave a note saying why.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = store::app_dir();
        let _ = std::fs::create_dir_all(&dir);
        // Append: a panic inside macOS callbacks is followed by a second
        // ("cannot unwind") that would hide the first.
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
            let _ = writeln!(f, "{}\n{info}\n", Local::now().to_rfc3339());
        }
        default_hook(info);
    }));
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--computer-mcp") {
        // Started by Claude Code as Halo's screen-control tools.
        computer::serve();
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-audio") {
        let secs = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(10);
        check_audio(secs);
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-contrast") {
        // x y w h of a screen area, in points: what's behind it, and how
        // solid auto contrast would make Halo's panel there.
        let n: Vec<f64> = args[i + 1..].iter().take(4).filter_map(|s| s.parse().ok()).collect();
        #[cfg(target_os = "macos")]
        if n.len() == 4 {
            match contrast::measure_once([n[0], n[1], n[2], n[3]]) {
                Ok((bright, need)) => println!("brightest 10%: {bright:.3} luminance; panel needs {:.0}% solid", need * 100.0),
                Err(e) => println!("couldn't measure: {e}"),
            }
        }
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-ask") {
        // Ask the assistant one question with connected accounts and screen
        // control on, printing each step it takes.
        let q = args.get(i + 1).cloned().unwrap_or_default();
        let Some(bin) = ai::find_claude_code() else {
            println!("Claude Code isn't installed");
            quit_now(1);
        };
        let powers = ai::Powers { accounts: true, computer: true };
        let res = ai::ask(
            &ai::Backend::ClaudeCode(bin),
            "",
            &q,
            "",
            &[],
            None,
            powers,
            &|s| println!("step: {s}"),
            &std::sync::atomic::AtomicBool::new(false),
        );
        match res {
            Ok(t) => println!("answer:\n{t}"),
            Err(e) => println!("failed: {e}"),
        }
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-prompter") {
        let script = args.get(i + 1).cloned().unwrap_or_default();
        let wav = args.get(i + 2).cloned().unwrap_or_default();
        check_prompter(&script, &wav);
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-speakers") {
        let side = if args.get(i + 1).map(|s| s.as_str()) == Some("mic") { Speaker::You } else { Speaker::Them };
        check_speakers(args.get(i + 2).map(|s| s.as_str()).unwrap_or_default(), side);
        quit_now(0);
    }
    if let Some(i) = args.iter().position(|a| a == "--check-file") {
        let path = args.get(i + 1).cloned().unwrap_or_default();
        let rms = args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let noise = args.get(i + 3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
        check_file(&path, rms, noise);
        quit_now(0);
    }
    let screenshot = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1).cloned());

    // macOS only grants the microphone to a real app, so a bare copy (as
    // started from the build folder) reopens itself as Halo.app.
    if screenshot.is_none() && !bundle::is_test_run() {
        if bundle::relaunch_as_app() {
            quit_now(0);
        }
        if !bundle::claim_single_instance() {
            quit_now(0);
        }
        bundle::ask_permissions();
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([WIDTH, FULL_HEIGHT])
        .with_min_inner_size([TINY_W, TINY_H])
        .with_decorations(false)
        .with_transparent(true)
        .with_has_shadow(false)
        .with_resizable(false);

    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    } else {
        viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnTop);
    }

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
    }

    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(HaloApp::new(cc, screenshot)))),
    );
    if let Err(e) = &result {
        eprintln!("{e}");
    }
    quit_now(if result.is_ok() { 0 } else { 1 })
}

/// Append a line to Halo's log (~/Library/Application Support/Halo/halo.log),
/// so a session that didn't record or save can be traced afterwards.
pub fn dlog(msg: impl AsRef<str>) {
    use std::io::Write;
    // Unit tests stay out of the real log.
    if cfg!(test) {
        return;
    }
    let dir = store::app_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("halo.log")) {
        let _ = writeln!(f, "{} {}", Local::now().format("%Y-%m-%d %H:%M:%S"), msg.as_ref());
    }
}

/// Leave without running C++ teardown: the GPU speech engine asserts during
/// process cleanup, which macOS would report as a crash on every quit.
fn quit_now(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    unsafe { libc::_exit(code) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Speaker {
    /// The call's sound (or, as a line, someone on it not yet told apart).
    Them,
    /// The microphone (or, as a line, the person using Halo).
    You,
    /// One particular other voice in this session (speakers.rs), from 1.
    Person(u8),
}

/// Names given to the voices of a session ("Speaker 2" -> "Sarah").
pub type Names = std::collections::HashMap<u8, String>;

impl Speaker {
    pub fn label(self, names: &Names) -> String {
        match self {
            Speaker::You => "You".into(),
            Speaker::Them => "Them".into(),
            Speaker::Person(n) => names.get(&n).cloned().unwrap_or_else(|| format!("Speaker {n}")),
        }
    }
}

const GLOW_TITLE: &str = "Halo Glow";

/// A short system sound ("Tink", "Pop") so a voice command is acknowledged
/// without looking.
fn chime(name: &str) {
    let path = format!("/System/Library/Sounds/{name}.aiff");
    let _ = std::process::Command::new("afplay").args(["-v", "0.5", &path]).spawn();
}

/// The listening halo: blue light pouring down from the top edge of `rect`,
/// across the whole width, whose lower edge ripples like a sound wave.
/// `fade` 0..1 shows it in and out; `level` 0..1 is how loud it is now.
fn paint_glow(p: &egui::Painter, rect: Rect, fade: f32, level: f32, t: f32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    const COLS: usize = 160;
    let blue = |a: f32| {
        // Soft alpha reads faint on a see-through window: lift it.
        let a = (a * fade).clamp(0.0, 1.0).sqrt();
        Color32::from_rgba_unmultiplied(0x1f, 0x6f, 0xff, (a * 235.0) as u8)
    };
    let mut mesh = Mesh::default();
    // Rows down from the edge: (fraction of the depth, brightness).
    // A smooth falloff with no hard edge to read as a line.
    const ROWS: [(f32, f32); 8] = [(0.0, 0.62), (0.07, 0.52), (0.16, 0.38), (0.28, 0.24), (0.42, 0.13), (0.58, 0.06), (0.78, 0.018), (1.0, 0.0)];
    for i in 0..=COLS {
        let u = i as f32 / COLS as f32;
        let x = rect.left() + u * rect.width();
        // Even across the whole width, a little fuller in the middle.
        let middle = (std::f32::consts::PI * u).sin();
        let shape = 0.85 + 0.15 * middle;
        // The wave: a few sines drifting at different speeds, taller when louder.
        let wave = 0.5 * (u * 13.0 - t * 2.3).sin()
            + 0.3 * (u * 29.0 + t * 3.7).sin()
            + 0.2 * (u * 53.0 - t * 5.9).sin();
        let breathe = 0.5 + 0.5 * (t * 1.4).sin();
        let depth = (34.0 + 12.0 * breathe + level * 125.0) * shape * (1.0 + 0.4 * level.sqrt() * wave);
        let depth = depth.clamp(6.0, rect.height());
        let bright = (0.7 + 0.3 * level) * (0.9 + 0.1 * middle);
        let base = mesh.vertices.len() as u32;
        for (frac, a) in ROWS {
            mesh.vertices.push(Vertex {
                pos: pos2(x, rect.top() + frac * depth),
                uv: WHITE_UV,
                color: blue(a * bright),
            });
        }
        if i > 0 {
            let prev = base - ROWS.len() as u32;
            for r in 0..ROWS.len() as u32 - 1 {
                mesh.add_triangle(prev + r, base + r, prev + r + 1);
                mesh.add_triangle(prev + r + 1, base + r, base + r + 1);
            }
        }
    }
    p.add(mesh);
}

/// A small live bar showing that sound is arriving, so recording without a
/// visible transcript still shows it's working.
fn level_meter(ui: &mut egui::Ui, side: usize, label: &str) -> egui::Response {
    let raw = audio::LEVEL[side].load(std::sync::atomic::Ordering::Relaxed) as f32 / 1e6;
    // Loudness on a log scale: about -60 dB empty, 0 dB full.
    let v = if raw > 0.0 { ((20.0 * raw.log10() + 60.0) / 60.0).clamp(0.0, 1.0) } else { 0.0 };
    let r = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(label).size(11.0).color(MUTED));
            let (rect, _) = ui.allocate_exact_size(vec2(34.0, 6.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(3), Color32::from_white_alpha(30));
            if v > 0.0 {
                let mut fill = rect;
                fill.set_width(rect.width() * v);
                p.rect_filled(fill, CornerRadius::same(3), PRIMARY);
            }
        })
        .response;
    ui.ctx().request_repaint_after(Duration::from_millis(80));
    r
}

/// Messages from background work to the window.
pub enum Ev {
    Answer(usize, Result<String, String>),
    CaptureDone,
    Engine(EngineState),
    Line(Speaker, String),
    Mic(Result<(), String>),
    System(Result<(), String>),
    Calls {
        apps: Option<Vec<String>>,
        device_busy: bool,
    },
    NotesSaved(String, PathBuf),
    NotesFailed(String),
    Shortcut(Action),
    /// Someone on this side is talking right now ("Currently talking...").
    Voice(Speaker, bool),
    /// Phrases waiting to be turned into text ("Transcribing...").
    Pending(usize),
    /// A capture went quiet (message) or recovered (None).
    Stall(Speaker, Option<String>),
    /// Everything said before listening stopped has been transcribed.
    Drained,
    /// Two voices turned out to be one person: Speaker (was) is Speaker (now).
    SameSpeaker(u8, u8),
    /// A phrase has been said and queued for transcribing.
    PhraseEnd(Speaker),
    /// The assistant took a step while answering exchange `.0`.
    Step(usize, String),
    /// A queued phrase was transcribed (text None: nothing recognisable).
    /// Comes before its Line; the f32 is how long it took to say, in seconds.
    PhraseDone(Speaker, f32, Option<String>),
}

/// A session that has ended, waiting for its last words to be transcribed
/// before its notes are written.
struct Closing {
    lines: Vec<(Speaker, String)>,
    names: Names,
    my_notes: String,
    started: DateTime<Local>,
    app: Option<String>,
    dur: Duration,
    since: Instant,
    /// Extra notes section (the teleprompter's).
    extra: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum ListenMode {
    Calls,
    Always,
    Manual,
}

impl ListenMode {
    fn from_str(s: &str) -> Self {
        match s {
            "always" => ListenMode::Always,
            "manual" => ListenMode::Manual,
            _ => ListenMode::Calls,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            ListenMode::Calls => "calls",
            ListenMode::Always => "always",
            ListenMode::Manual => "manual",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Chat,
    History,
    Settings,
    Prompter,
}

#[derive(Clone, Copy, PartialEq)]
enum DetailTab {
    Summary,
    Transcript,
}

struct Exchange {
    /// What the list shows ("Assist" for the one-click helper).
    label: String,
    answer: String,
    shown: usize,
    pending: bool,
    failed: bool,
    used_screen: bool,
    ready_at: Option<Instant>,
    /// What the assistant has done so far while answering ("Google Calendar: list events").
    steps: Vec<String>,
    /// Set to stop the assistant mid-answer.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

struct Settings2 {
    see_through: f32,
    mode: ListenMode,
    language: Language,
    model: String,
    use_screen: bool,
    undetectable: bool,
    use_claude_code: bool,
    hide_intro: bool,
    prompter_size: f32,
    auto_contrast: bool,
    glow: bool,
    pin_center: bool,
    act_accounts: bool,
    control_computer: bool,
    voice_commands: bool,
    voices: bool,
}

struct HaloApp {
    ctx: egui::Context,
    screenshot_path: Option<String>,
    frames: u32,
    screenshot_requested: bool,
    placed: bool,

    // window
    ns_view: usize,
    /// The listening glow under the menu bar: smoothed loudness, fade, and
    /// whether its window has been styled (and hidden from capture or not).
    glow_level: f32,
    glow_fade: f32,
    glow_styled: Option<bool>,
    hidden_applied: Option<bool>,
    capturing: bool,
    shortcuts: Option<platform::Shortcuts>,

    // ui state
    collapsed: bool,
    view: View,
    detail_tab: DetailTab,
    show_transcript: bool,
    input: String,
    exchanges: Vec<Exchange>,
    scroll_to_bottom: bool,
    scroll_by: f32,
    banner: Option<(String, Option<PathBuf>, bool)>,

    // settings
    settings: Settings2,
    api_key: String,
    key_saved: String,
    /// The `claude` command, when Claude Code is installed.
    claude_code: Option<PathBuf>,
    show_key: bool,

    // listening
    listening: bool,
    auto_started: bool,
    /// The current session was started because a meeting began.
    call_session: bool,
    capture: Option<audio::Capture>,
    speech_tx: Option<Sender<SpeechCmd>>,
    engine: EngineState,
    mic: Option<Result<(), String>>,
    system: Option<Result<(), String>>,
    listen_started: Option<Instant>,
    listen_elapsed: Duration,
    meeting_started: Option<DateTime<Local>>,
    meeting_app: Option<String>,
    transcript: Vec<(Speaker, String)>,
    my_notes: String,
    last_line_at: Instant,
    voice: [bool; 2],
    pending: usize,
    stall_you: Option<String>,
    stall_them: Option<String>,

    // inactivity ("Are you still there?")
    activity_sig: (usize, usize),
    last_activity: Instant,
    inactivity_since: Option<Instant>,

    // call detection
    call_apps: Vec<String>,
    call_seen: u32,
    call_gone_since: Option<Instant>,
    call_detection_supported: bool,
    suppressed_this_call: bool,

    // history
    notes_pending: usize,
    closing: Option<Closing>,

    // teleprompter
    prompter: prompter::Prompter,
    /// Following the reader (Start pressed and not stopped).
    prompter_on: bool,
    /// The script being typed in the editor.
    script_draft: String,
    prompter_editing: bool,
    /// Shown scroll position of the script, eased toward the reading line.
    prompter_scroll: f32,
    prompter_wheel: f32,
    /// Whether the speech engine was told to cut short phrases.
    quick_sent: bool,
    last_tick: Instant,
    /// Where the panel was drawn last frame, in window points.
    panel_rect: Option<Rect>,

    // tucked into the menu bar
    docked: bool,
    /// The window is being dragged (to notice it being pushed to the top).
    dragging_window: bool,
    /// Where it was and whether it was small, before tucking away.
    before_dock: Option<(egui::Pos2, bool)>,
    /// The size and place the window was asked to take when tucking away or
    /// coming back; asked again until macOS has applied it (it can ignore a
    /// resize at the end of a drag).
    want_frame: Option<WantFrame>,
    /// The teleprompter's notes box is open.
    prompter_notes: bool,
    /// Halo shrank to its pill so the assistant could use the screen; the
    /// answer (this exchange) opens it again.
    tucked_for: Option<usize>,
    /// Until when the next thing said is a request ("Halo" said on its
    /// own, or Cmd+Shift+Space).
    voice_armed: Option<Instant>,
    /// Names given to this session's voices, and the one being renamed.
    speaker_names: Names,
    renaming: Option<(u8, String)>,
    /// Listening stopped just now, so the speech engine is finishing up.
    flush_sent: bool,
    meetings: Vec<store::SavedMeeting>,
    selected_meeting: usize,

    tx: Sender<Ev>,
    rx: Receiver<Ev>,
}

impl HaloApp {
    fn new(cc: &eframe::CreationContext<'_>, screenshot_path: Option<String>) -> Self {
        let ctx = cc.egui_ctx.clone();
        setup_style(&ctx);
        let (tx, rx) = channel();
        let checking = screenshot_path.is_some();

        let s = if checking { store::Settings::default() } else { store::load_settings() };
        let settings = Settings2 {
            see_through: s.see_through,
            mode: ListenMode::from_str(&s.listen_mode),
            language: if s.language == "any" { Language::Any } else { Language::English },
            model: s.model,
            use_screen: s.use_screen,
            undetectable: s.undetectable,
            use_claude_code: s.use_claude_code,
            hide_intro: s.hide_intro,
            prompter_size: s.prompter_size.clamp(16.0, 48.0),
            auto_contrast: s.auto_contrast,
            glow: s.glow,
            pin_center: s.pin_center,
            act_accounts: s.act_accounts,
            control_computer: s.control_computer,
            voice_commands: s.voice_commands,
            voices: s.voices,
        };
        set_see_through(settings.see_through);
        if settings.control_computer && screenshot_path.is_none() && !computer::trusted() {
            // Lists Halo under Accessibility and shows macOS's prompt.
            computer::request_accessibility();
        }
        let api_key = if checking {
            String::new()
        } else {
            store::load_key()
                .or_else(|| std::env::var("ANTHROPIC_API_KEY").ok())
                .unwrap_or_default()
        };

        let mut app = Self {
            ctx: ctx.clone(),
            screenshot_path,
            frames: 0,
            screenshot_requested: false,
            placed: false,
            ns_view: 0,
            glow_level: 0.0,
            glow_fade: 0.0,
            glow_styled: None,
            hidden_applied: None,
            capturing: false,
            shortcuts: None,
            collapsed: false,
            view: View::Chat,
            detail_tab: DetailTab::Summary,
            show_transcript: false,
            input: String::new(),
            exchanges: Vec::new(),
            scroll_to_bottom: false,
            scroll_by: 0.0,
            banner: None,
            settings,
            key_saved: api_key.clone(),
            api_key,
            claude_code: if checking { None } else { ai::find_claude_code() },
            show_key: false,
            listening: false,
            auto_started: false,
            call_session: false,
            capture: None,
            speech_tx: None,
            engine: EngineState::Off,
            mic: None,
            system: None,
            listen_started: None,
            listen_elapsed: Duration::ZERO,
            meeting_started: None,
            meeting_app: None,
            transcript: Vec::new(),
            my_notes: String::new(),
            last_line_at: Instant::now(),
            voice: [false, false],
            pending: 0,
            stall_you: None,
            stall_them: None,
            activity_sig: (0, 0),
            last_activity: Instant::now(),
            inactivity_since: None,
            call_apps: Vec::new(),
            call_seen: 0,
            call_gone_since: None,
            call_detection_supported: true,
            suppressed_this_call: false,
            notes_pending: 0,
            closing: None,
            prompter: prompter::Prompter::new(String::new()),
            prompter_on: false,
            script_draft: String::new(),
            prompter_editing: true,
            prompter_scroll: 0.0,
            prompter_wheel: 0.0,
            quick_sent: false,
            last_tick: Instant::now(),
            panel_rect: None,
            docked: false,
            dragging_window: false,
            before_dock: None,
            want_frame: None,
            prompter_notes: false,
            tucked_for: None,
            voice_armed: None,
            speaker_names: Names::new(),
            renaming: None,
            flush_sent: false,
            meetings: Vec::new(),
            selected_meeting: 0,
            tx,
            rx,
        };

        match std::env::var("HALO_VIEW").as_deref() {
            Ok("history") => app.view = View::History,
            Ok("settings") => app.view = View::Settings,
            Ok(v @ ("prompter" | "prompter-edit" | "prompter-notes")) => {
                // Only for checking how the teleprompter looks.
                app.view = View::Prompter;
                app.script_draft = demo::SCRIPT.to_string();
                app.prompter = prompter::Prompter::new(demo::SCRIPT.to_string());
                app.prompter_editing = v == "prompter-edit";
                app.prompter_notes = v == "prompter-notes";
                if v != "prompter-edit" {
                    app.prompter.jump(46);
                    app.prompter.pos = 46.0;
                    app.prompter.wpm = 152.0;
                    app.prompter.measured = true;
                    app.prompter_on = true;
                    app.listening = true;
                    app.voice[0] = true;
                    app.mic = Some(Ok(()));
                    app.system = Some(Ok(()));
                    app.engine = EngineState::Ready;
                    app.meeting_started = Some(Local::now());
                    app.listen_started = Some(Instant::now() - Duration::from_secs(95));
                }
            }
            _ => {}
        }

        if std::env::var("HALO_PREVIEW").is_ok() {
            // Only for checking how a live call looks; no microphone is used.
            app.listening = true;
            app.auto_started = true;
            app.meeting_app = Some("Zoom".into());
            app.meeting_started = Some(Local::now());
            app.listen_started = Some(Instant::now() - Duration::from_secs(754));
            app.mic = Some(Ok(()));
            app.system = Some(Ok(()));
            app.engine = EngineState::Ready;
            for (who, line) in demo::TRANSCRIPT {
                let sp = match who {
                    1 => Speaker::You,
                    0 => Speaker::Person(1),
                    n => Speaker::Person(*n),
                };
                app.transcript.push((sp, line.to_string()));
            }
            app.speaker_names.insert(1, "Dana".into());
            app.show_transcript = std::env::var("HALO_VIEW").as_deref() == Ok("transcript");
            app.my_notes = "Budget tight this quarter\nSend checklist".into();
            app.assist();
            if let Some(ex) = app.exchanges.last_mut() {
                ex.pending = false;
                ex.ready_at = None;
                ex.shown = ex.answer.chars().count();
            }
        } else if !checking {
            if let Some(p) = store::recover_draft() {
                dlog(format!("recovered an unfinished session: {}", p.display()));
                app.banner = Some(("Recovered the transcript of a session that didn't finish".into(), Some(p), false));
            }
            app.meetings = store::list_meetings();
            app.script_draft = store::load_script();
            app.prompter = prompter::Prompter::new(app.script_draft.clone());
            app.prompter_editing = app.prompter.words.is_empty();
            app.shortcuts = platform::Shortcuts::start(app.tx.clone(), ctx);
            calls::spawn_watcher(app.tx.clone(), app.ctx.clone());
            contrast::spawn(app.ctx.clone());
            dlog(format!("Halo started (listen mode: {})", app.settings.mode.as_str()));
            match app.settings.mode {
                ListenMode::Always => app.start_listening(None),
                // Get the speech engine ready before the first call.
                ListenMode::Calls => app.ensure_engine(),
                ListenMode::Manual => {}
            }
        }
        app
    }

    /// Where answers come from: Claude Code when chosen and installed,
    /// otherwise the API key, otherwise nothing (sample answers).
    fn backend(&self) -> Option<ai::Backend> {
        if self.settings.use_claude_code {
            if let Some(p) = &self.claude_code {
                return Some(ai::Backend::ClaudeCode(p.clone()));
            }
        }
        let k = self.api_key.trim();
        if k.is_empty() {
            None
        } else {
            Some(ai::Backend::ApiKey(k.to_string()))
        }
    }

    fn has_key(&self) -> bool {
        self.backend().is_some()
    }

    fn in_session(&self) -> bool {
        self.listening || self.meeting_started.is_some()
    }

    fn save_settings(&self) {
        if self.screenshot_path.is_some() {
            return;
        }
        store::save_settings(&store::Settings {
            see_through: self.settings.see_through,
            listen_mode: self.settings.mode.as_str().into(),
            language: if self.settings.language == Language::Any { "any" } else { "english" }.into(),
            model: self.settings.model.clone(),
            use_screen: self.settings.use_screen,
            undetectable: self.settings.undetectable,
            use_claude_code: self.settings.use_claude_code,
            hide_intro: self.settings.hide_intro,
            prompter_size: self.settings.prompter_size,
            auto_contrast: self.settings.auto_contrast,
            glow: self.settings.glow,
            pin_center: self.settings.pin_center,
            act_accounts: self.settings.act_accounts,
            control_computer: self.settings.control_computer,
            voice_commands: self.settings.voice_commands,
            voices: self.settings.voices,
        });
    }

    fn listen_time(&self) -> Duration {
        match self.listen_started {
            Some(start) if self.listening => self.listen_elapsed + start.elapsed(),
            _ => self.listen_elapsed,
        }
    }

    // ------------------------------------------------------------ listening

    fn ensure_engine(&mut self) {
        if self.speech_tx.is_none() {
            self.quick_sent = false;
            let tx = speech::spawn(self.settings.language, self.tx.clone(), self.ctx.clone());
            let _ = tx.send(SpeechCmd::Voices(self.settings.voices));
            self.speech_tx = Some(tx);
            if self.engine == EngineState::Off {
                self.engine = EngineState::Loading;
            }
        }
    }

    fn restart_engine(&mut self) {
        if let Some(tx) = self.speech_tx.take() {
            let _ = tx.send(SpeechCmd::Quit);
        }
        self.engine = EngineState::Off;
        let was = self.listening;
        self.capture = None;
        if was || self.settings.mode != ListenMode::Manual {
            self.ensure_engine();
        }
        if was {
            self.capture = self
                .speech_tx
                .clone()
                .map(|s| audio::start(s, self.tx.clone(), self.ctx.clone()));
        }
    }

    fn start_listening(&mut self, app: Option<String>) {
        if self.listening {
            return;
        }
        dlog(format!("start listening (call app: {app:?}, engine: {:?})", self.engine));
        self.ensure_engine();
        if let Some(s) = self.speech_tx.clone() {
            self.mic = None;
            self.system = None;
            self.capture = Some(audio::start(s, self.tx.clone(), self.ctx.clone()));
        }
        self.listening = true;
        self.auto_started = app.is_some() || self.settings.mode == ListenMode::Always;
        self.call_session = app.is_some();
        self.listen_started = Some(Instant::now());
        self.last_line_at = Instant::now();
        self.last_activity = Instant::now();
        if self.meeting_started.is_none() {
            self.meeting_started = Some(Local::now());
            self.listen_elapsed = Duration::ZERO;
            self.speaker_names.clear();
            self.renaming = None;
            if let Some(s) = &self.speech_tx {
                let _ = s.send(SpeechCmd::NewSession);
            }
        }
        if app.is_some() {
            self.meeting_app = app;
        }
        // Sessions just record; the transcript stays out of the way until asked for.
        self.show_transcript = false;
        if self.view == View::History {
            self.view = View::Chat;
        }
    }

    /// Stop listening; when `finish` is set, the session ends and notes are made.
    fn stop_listening(&mut self, finish: bool) {
        dlog(format!("stop listening (finish: {finish}, lines: {})", self.transcript.len()));
        if self.listening {
            self.listen_elapsed = self.listen_time();
            self.listening = false;
            self.listen_started = None;
            self.capture = None;
            self.voice = [false, false];
            self.stall_you = None;
            self.stall_them = None;
            if let Some(s) = &self.speech_tx {
                let _ = s.send(SpeechCmd::Flush);
                self.flush_sent = true;
            }
        }
        if finish {
            self.inactivity_since = None;
            self.finish_meeting();
        }
    }

    /// Keep the session so far on disk, in the same shape as finished notes.
    fn save_draft(&self) {
        if self.screenshot_path.is_some() || std::env::var("HALO_PREVIEW").is_ok() {
            return;
        }
        let started = self.meeting_started.unwrap_or_else(Local::now);
        let title = match &self.meeting_app {
            Some(a) => format!("Call on {a}, {}", started.format("%-d %b %H:%M")),
            None => format!("Session, {}", started.format("%-d %b %H:%M")),
        };
        let mut md = format!(
            "# {title}\n_{} · recovered, unfinished_\n\n",
            started.format("%a %-d %b %Y, %H:%M")
        );
        if !self.my_notes.trim().is_empty() {
            md.push_str(&format!("## My notes\n{}\n\n", self.my_notes.trim()));
        }
        md.push_str("## Transcript\n");
        for (s, t) in &self.transcript {
            md.push_str(&format!("- **{}**: {}\n", s.label(&self.speaker_names), t));
        }
        let stem = format!("{} {}", started.format("%Y-%m-%d %H%M"), store::safe_name(&title));
        store::save_draft(&session_key(started), &stem, &md);
    }

    /// Tell the background checker where the panel is, and ease the panel's
    /// solidity toward what the background behind it needs.
    fn auto_contrast_step(&mut self, ctx: &egui::Context) {
        let user = f32::from_bits(OPACITY.load(Ordering::Relaxed));
        let active = self.settings.auto_contrast
            && self.screenshot_path.is_none()
            && !self.collapsed
            && !self.docked
            && user < 0.97;
        let area = if active {
            match (self.outer_rect(), self.panel_rect) {
                (Some(win), Some(p)) => Some([
                    (win.left() + p.left()) as f64,
                    (win.top() + p.top()) as f64,
                    p.width() as f64,
                    p.height() as f64,
                ]),
                _ => None,
            }
        } else {
            None
        };
        contrast::set_area(area);
        let target = if active { contrast::needed() } else { 0.0 };
        let cur = f32::from_bits(AUTO_FLOOR.load(Ordering::Relaxed));
        if (target - cur).abs() > 0.004 {
            // Firm up quickly when text gets hard to read; ease off slowly.
            let dt = ctx.input(|i| i.stable_dt).min(0.1);
            let rate = if target > cur { 12.0 } else { 3.0 };
            let next = cur + (target - cur) * (dt * rate).min(1.0);
            AUTO_FLOOR.store(next.to_bits(), Ordering::Relaxed);
            ctx.request_repaint();
        } else if cur != target {
            AUTO_FLOOR.store(target.to_bits(), Ordering::Relaxed);
        }
    }

    fn finish_meeting(&mut self) {
        // Only one session waits at a time.
        self.finalize_closing();
        self.prompter_on = false;
        let closing = Closing {
            lines: std::mem::take(&mut self.transcript),
            names: self.speaker_names.clone(),
            my_notes: std::mem::take(&mut self.my_notes),
            started: self.meeting_started.take().unwrap_or_else(Local::now),
            app: self.meeting_app.take(),
            dur: self.listen_elapsed,
            since: Instant::now(),
            extra: self.prompter.summary(),
        };
        // The next session's notes start a fresh reading record.
        self.prompter.used = false;
        self.prompter.covered.iter_mut().for_each(|c| *c = false);
        self.listen_elapsed = Duration::ZERO;
        self.notes_pending += 1;
        self.closing = Some(closing);
        if !std::mem::take(&mut self.flush_sent) {
            self.finalize_closing();
        }
    }

    /// Write the notes of the session that ended.
    fn finalize_closing(&mut self) {
        let Some(c) = self.closing.take() else { return };
        let Closing { lines, names, my_notes, started, app, dur, extra, .. } = c;
        if lines.is_empty() && my_notes.trim().is_empty() {
            dlog("session ended with nothing heard: no notes saved");
            self.notes_pending = self.notes_pending.saturating_sub(1);
            store::clear_draft(&session_key(started));
            return;
        }
        dlog(format!("writing notes for {} line(s)", lines.len()));
        let backend = self.backend();
        let model = self.settings.model.trim().to_string();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = write_notes(
                backend.as_ref(),
                &model,
                &lines,
                &names,
                &my_notes,
                started,
                dur,
                app.as_deref(),
                extra.as_deref(),
            );
            if res.is_ok() {
                store::clear_draft(&session_key(started));
            }
            let _ = tx.send(match res {
                Ok((title, path)) => Ev::NotesSaved(title, path),
                Err(e) => Ev::NotesFailed(e),
            });
            ctx.request_repaint();
        });
    }

    /// The control pill's session button (and Cmd Shift \).
    fn toggle_session(&mut self) {
        if self.in_session() {
            if self.auto_started && !self.call_apps.is_empty() {
                // Don't start again until this call ends.
                self.suppressed_this_call = true;
            }
            self.stop_listening(true);
        } else {
            self.start_listening(None);
            self.auto_started = false;
            if self.collapsed {
                self.set_collapsed(false);
            }
        }
    }

    fn pause_or_resume(&mut self) {
        if self.listening {
            if self.auto_started && !self.call_apps.is_empty() {
                self.suppressed_this_call = true;
            }
            self.stop_listening(false);
        } else {
            let auto = self.auto_started;
            self.start_listening(None);
            self.auto_started = auto;
        }
    }

    // ------------------------------------------------------------ window

    fn outer_rect(&self) -> Option<Rect> {
        self.ctx.input(|i| i.viewport().outer_rect)
    }

    fn set_collapsed(&mut self, collapsed: bool) {
        // Anything that needs the panel brings Halo back out of the menu bar.
        if self.docked {
            if !collapsed {
                self.undock(false);
            }
            return;
        }
        if self.collapsed == collapsed {
            return;
        }
        self.collapsed = collapsed;
        let size = if collapsed { vec2(TINY_W, TINY_H) } else { vec2(WIDTH, FULL_HEIGHT) };
        let r = self.outer_rect();
        self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        // Keep the pill where it is on screen while the window changes size.
        if let Some(r) = r {
            let dx = (r.width() - size.x) / 2.0;
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(r.left() + dx, r.top())));
        }
        self.ctx.request_repaint();
    }

    /// Pushed up against the menu bar and let go: tuck into a small tab there.
    fn dock(&mut self) {
        let Some(r) = self.outer_rect() else { return };
        let (bar_h, notch) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
        let mon_w = self.ctx.input(|i| i.viewport().monitor_size).map(|m| m.x).unwrap_or(r.center().x * 2.0);
        self.before_dock = Some((r.min, self.collapsed));
        self.docked = true;
        let h = dock_height(bar_h);
        // Beside a camera notch, not under it.
        let x = if notch { mon_w / 2.0 + 110.0 } else { (mon_w - DOCK_W) / 2.0 };
        platform::set_above_menu_bar(self.ns_view, true);
        self.ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(DOCK_W, h)));
        self.request_frame(vec2(DOCK_W, h), pos2(x.round(), ((bar_h - h) / 2.0).round()));
        dlog("tucked into the menu bar");
        self.ctx.request_repaint();
    }

    /// Come back out of the menu bar (`small`: as just the pill).
    fn undock(&mut self, small: bool) {
        if !self.docked {
            return;
        }
        self.docked = false;
        let (pos, was_small) = self.before_dock.take().unwrap_or((pos2(0.0, 0.0), false));
        self.collapsed = small || was_small;
        platform::set_above_menu_bar(self.ns_view, false);
        let size = if self.collapsed { vec2(TINY_W, TINY_H) } else { vec2(WIDTH, FULL_HEIGHT) };
        self.ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(TINY_W, TINY_H)));
        // Back where it was, but clear of the menu bar so it doesn't tuck away again.
        let (bar_h, _) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
        let y = pos.y.max(bar_h + TOP_OFFSET - PAD);
        self.request_frame(size, pos2(pos.x, y));
    }

    /// Ask for a window size and place, and keep checking it took.
    fn request_frame(&mut self, size: Vec2, pos: egui::Pos2) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        let now = Instant::now();
        self.want_frame = Some(WantFrame { size, pos, since: now, last_sent: now });
        self.ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// macOS can drop a resize or move (at the end of a drag, say): if the
    /// window isn't the size and place asked for, ask again.
    fn enforce_frame(&mut self) {
        let Some(mut w) = self.want_frame else { return };
        let (inner, outer) = self.ctx.input(|i| (i.viewport().inner_rect, i.viewport().outer_rect));
        let ok = match (inner, outer) {
            (Some(i), Some(o)) => (i.size() - w.size).length() < 1.5 && (o.min - w.pos).length() < 2.0,
            _ => false,
        };
        // While tucked away the tab size always holds. Coming back out, keep
        // watching for a while: macOS can undo a resize after first applying it.
        if !self.docked && w.since.elapsed() > Duration::from_secs(2) {
            if !ok {
                dlog(format!("window didn't take its size: wanted {:?} at {:?}, is {inner:?}", w.size, w.pos));
            }
            self.want_frame = None;
            return;
        }
        if !ok && w.last_sent.elapsed() > Duration::from_millis(100) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(w.size));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(w.pos));
            w.last_sent = Instant::now();
            self.want_frame = Some(w);
        }
        if !ok || !self.docked {
            self.ctx.request_repaint_after(Duration::from_millis(60));
        } else {
            // Tucked away and right: just look now and then.
            self.ctx.request_repaint_after(Duration::from_millis(400));
        }
    }

    /// After dragging the window: pushed all the way up means tuck away.
    fn check_dock(&mut self) {
        if !self.dragging_window || platform::mouse_down() {
            return;
        }
        self.dragging_window = false;
        let Some(r) = self.outer_rect() else { return };
        let (bar_h, _) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
        // At or above the menu bar line (macOS may stop it there, or let it
        // go further) is "pushed up"; the bottom must still be on screen.
        if r.top() <= bar_h + 6.0 && r.bottom() > bar_h {
            self.dock();
        }
    }

    /// The small tab in the menu bar: click (or drag down) to bring Halo back.
    fn dock_tab(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let resp = ui.interact(rect, ui.scope_id().with("dock_tab"), Sense::click_and_drag());
        let p = ui.painter();
        let r = rect.height() / 2.0;
        let hovered = resp.hovered();
        // No pill of its own: it sits in the menu bar like the other items,
        // with the same faint highlight when the pointer is over it.
        if hovered {
            p.rect_filled(rect, 6.0, Color32::from_white_alpha(38));
        }
        let logo = pos2(rect.left() + r + 2.0, rect.center().y);
        draw_logo(p, logo, (r - 3.0).max(6.0));
        let font = FontId::proportional((rect.height() * 0.52).clamp(11.0, 14.0));
        let at = logo + vec2(r + 1.0, 0.0);
        // A soft shadow keeps the name readable over a light menu bar.
        p.text(at + vec2(0.0, 0.5), egui::Align2::LEFT_CENTER, APP_NAME, font.clone(), Color32::from_black_alpha(90));
        let name = p.text(at, egui::Align2::LEFT_CENTER, APP_NAME, font, Color32::WHITE);
        if self.listening {
            let pulse = (ui.input(|i| i.time) * 3.0).sin() as f32 * 0.5 + 0.5;
            p.circle_filled(pos2(name.right() + 8.0, rect.center().y), 3.5, LIVE.gamma_multiply(0.55 + 0.45 * pulse));
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        let tip = if self.listening { "Halo is recording. Click to bring it back." } else { "Click to bring Halo back" };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() || resp.drag_started() {
            self.undock(false);
        }
    }

    /// Where the window goes to sit at the top middle of its screen, just
    /// under the camera, for eye contact while reading.
    fn center_pos(&self) -> Option<egui::Pos2> {
        let r = self.outer_rect()?;
        let (x, top, w) = platform::screen_top(self.ns_view)?;
        let (bar_h, _) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
        Some(pos2((x + (w - r.width()) / 2.0).round(), top + bar_h + TOP_OFFSET - PAD))
    }

    /// While pinned, put the window back under the camera whenever it has
    /// moved or changed width (collapsed, opened).
    fn keep_centered(&mut self) {
        if !self.settings.pin_center
            || self.docked
            || self.dragging_window
            || self.want_frame.is_some()
            || self.screenshot_path.is_some()
            || platform::mouse_down()
        {
            return;
        }
        if let (Some(r), Some(want)) = (self.outer_rect(), self.center_pos()) {
            if (r.min - want).length() > 1.0 {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(want));
            }
        }
    }

    /// Voice commands: "Halo, ..." from the user's own microphone.
    fn on_voice_line(&mut self, text: &str) {
        let armed = self.voice_armed.take().is_some_and(|until| Instant::now() < until);
        if !self.settings.voice_commands && !armed {
            return;
        }
        match voice::parse(text) {
            voice::Heard::Wake => {
                self.voice_armed = Some(Instant::now() + Duration::from_secs(12));
                chime("Pop");
                dlog("voice: listening for a request");
            }
            voice::Heard::Stop => {
                let mut stopped = 0;
                for ex in self.exchanges.iter().filter(|e| e.pending) {
                    ex.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    stopped += 1;
                }
                chime("Tink");
                dlog(format!("voice: stop ({stopped} running)"));
            }
            voice::Heard::Command(c) => self.voice_command(c),
            voice::Heard::Nothing if armed => self.voice_command(text.trim().to_string()),
            voice::Heard::Nothing => {}
        }
    }

    /// The next thing said is the request, no "Halo" needed (the mic
    /// button by the question box, or Cmd+Shift+Space).
    fn arm_voice(&mut self) {
        if !self.in_session() {
            self.start_listening(None);
            self.auto_started = false;
        } else if !self.listening {
            self.pause_or_resume();
        }
        self.voice_armed = Some(Instant::now() + Duration::from_secs(25));
        chime("Pop");
        dlog("voice: listening for a request (button)");
    }

    fn voice_command(&mut self, command: String) {
        if command.trim().is_empty() {
            return;
        }
        dlog(format!("voice: request ({} chars)", command.len()));
        chime("Tink");
        let label = format!("🎙 {command}");
        let question = format!(
            "I just said this out loud to you (speech recognition, so allow for small mistakes): \"{command}\""
        );
        self.ask_labeled(label, question);
    }

    fn set_pin_center(&mut self, on: bool) {
        self.settings.pin_center = on;
        self.save_settings();
        dlog(if on { "pinned under the camera" } else { "unpinned" });
    }

    fn move_by(&mut self, d: Vec2) {
        if let Some(r) = self.outer_rect() {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::OuterPosition(r.min + d));
        }
    }

    /// Centre the pill near the top of the screen.
    fn reset_position(&mut self) {
        let mon = self.ctx.input(|i| i.viewport().monitor_size);
        if let Some(m) = mon {
            let w = if self.collapsed { TINY_W } else { WIDTH };
            let menu_bar = 33.0;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(
                ((m.x - w) / 2.0).round(),
                menu_bar + TOP_OFFSET - PAD,
            )));
        }
    }

    /// While listening, a blue halo hangs from the bottom of the menu bar and
    /// breathes with the sound (your voice and the call's). It lives in its
    /// own see-through window that clicks pass straight through.
    fn glow_step(&mut self, ctx: &egui::Context) {
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
        let on = self.listening && self.settings.glow && self.screenshot_path.is_none();
        let target = if on { 1.0 } else { 0.0 };
        self.glow_fade += (target - self.glow_fade) * (1.0 - (-dt * if on { 4.0 } else { 3.0 }).exp());
        if !on && self.glow_fade < 0.01 {
            self.glow_fade = 0.0;
            self.glow_level = 0.0;
            self.glow_styled = None;
            return;
        }
        // Loudness of whichever side is louder, on the meter's log scale.
        let loud = |side: usize| {
            let raw = audio::LEVEL[side].load(std::sync::atomic::Ordering::Relaxed) as f32 / 1e6;
            if raw > 0.0 { ((20.0 * raw.log10() + 55.0) / 45.0).clamp(0.0, 1.0) } else { 0.0 }
        };
        let level = loud(0).max(loud(1));
        // Jump up with the sound, settle back slowly.
        let rate = if level > self.glow_level { 18.0 } else { 3.5 };
        self.glow_level += (level - self.glow_level) * (1.0 - (-dt * rate).exp());

        let Some((x, top, w)) = platform::screen_top(self.ns_view) else { return };
        let (bar_h, _) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
        const GLOW_H: f32 = 200.0;
        let hidden = self.settings.undetectable || self.capturing;
        let id = egui::ViewportId::from_hash_of("halo_glow");
        let builder = egui::ViewportBuilder::default()
            .with_title(GLOW_TITLE)
            .with_position(pos2(x, top + bar_h))
            .with_inner_size(vec2(w, GLOW_H))
            .with_decorations(false)
            .with_transparent(true)
            .with_has_shadow(false)
            .with_resizable(false)
            .with_mouse_passthrough(true)
            .with_active(false)
            .with_taskbar(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop);
        let fade = self.glow_fade;
        let level = self.glow_level;
        let t = ctx.input(|i| i.time) as f32;
        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            // macOS can shift a new window down; put it back on the edge.
            let want = pos2(x, top + bar_h);
            if let Some(r) = ui.ctx().input(|i| i.viewport().outer_rect) {
                if (r.min - want).length() > 1.0 {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::OuterPosition(want));
                }
            }
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                paint_glow(ui.painter(), ui.max_rect(), fade, level, t);
            });
        });
        if self.glow_styled != Some(hidden) && platform::style_overlay(GLOW_TITLE, hidden) {
            self.glow_styled = Some(hidden);
        }
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn apply_capture_hiding(&mut self, frame: &eframe::Frame) {
        if self.ns_view == 0 {
            self.ns_view = platform::view_of(frame);
            // Show and hide without macOS's window animation.
            platform::disable_window_animations(self.ns_view);
        }
        let want = self.settings.undetectable || self.capturing;
        if self.ns_view != 0 && self.hidden_applied != Some(want) {
            platform::set_hidden_from_capture(self.ns_view, want);
            self.hidden_applied = Some(want);
        }
    }

    // ------------------------------------------------------------ asking

    fn assist(&mut self) {
        let prompt = if self.in_session() {
            "I'm in a conversation right now and want help without typing a question. \
             Using what's on my screen and what was just said, tell me what I should say or do next."
        } else {
            "Using what's on my screen, work out what I most likely need right now and give me \
             the most useful help for this moment."
        };
        self.ask_labeled("Assist".into(), prompt.into());
    }

    fn ask(&mut self, question: String) {
        let q = question.trim().to_string();
        self.ask_labeled(q.clone(), q);
    }

    fn ask_labeled(&mut self, label: String, question: String) {
        if question.trim().is_empty() {
            return;
        }
        if self.collapsed {
            self.set_collapsed(false);
        }
        self.view = View::Chat;
        let idx = self.exchanges.len();
        let used_screen = self.settings.use_screen && self.has_key();
        let mut ex = Exchange {
            label: label.clone(),
            answer: String::new(),
            shown: 0,
            pending: true,
            failed: false,
            used_screen,
            ready_at: None,
            steps: Vec::new(),
            cancel: Default::default(),
        };

        if self.has_key() {
            if used_screen {
                // Keep our own window out of the picture.
                self.capturing = true;
                if self.ns_view != 0 {
                    platform::set_hidden_from_capture(self.ns_view, true);
                    self.hidden_applied = Some(true);
                }
            }
            let Some(backend) = self.backend() else { return };
            let model = self.settings.model.trim().to_string();
            let transcript = transcript_text(&self.transcript, &self.speaker_names);
            let history: Vec<(String, String)> = self
                .exchanges
                .iter()
                .filter(|e| !e.pending && !e.failed)
                .map(|e| (e.label.clone(), e.answer.clone()))
                .collect();
            let tx = self.tx.clone();
            let ctx = self.ctx.clone();
            let powers = ai::Powers {
                accounts: self.settings.act_accounts,
                computer: self.settings.control_computer,
            };
            let cancel = ex.cancel.clone();
            std::thread::spawn(move || {
                let shot = if used_screen {
                    std::thread::sleep(Duration::from_millis(60));
                    let s = ai::capture_screen();
                    let _ = tx.send(Ev::CaptureDone);
                    ctx.request_repaint();
                    s
                } else {
                    None
                };
                let step_tx = tx.clone();
                let step_ctx = ctx.clone();
                let on_step = move |s: String| {
                    let _ = step_tx.send(Ev::Step(idx, s));
                    step_ctx.request_repaint();
                };
                let res = ai::ask(&backend, &model, &question, &transcript, &history, shot, powers, &on_step, &cancel);
                let _ = tx.send(Ev::Answer(idx, res));
                ctx.request_repaint();
            });
        } else {
            let sample_q = if label == "Assist" { "what should i say" } else { question.as_str() };
            ex.answer = demo::sample_answer(sample_q, &self.transcript);
            ex.ready_at = Some(Instant::now() + Duration::from_millis(500));
        }
        self.exchanges.push(ex);
        self.scroll_to_bottom = true;
    }

    fn submit(&mut self) {
        if self.input.trim().is_empty() {
            self.assist();
        } else {
            let q = std::mem::take(&mut self.input);
            self.ask(q);
        }
    }

    fn new_chat(&mut self) {
        // The chat is kept while a session is running.
        if self.in_session() {
            return;
        }
        self.exchanges.clear();
        self.input.clear();
        self.view = View::Chat;
    }

    // ------------------------------------------------------------ events

    fn tick(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Ev::Step(idx, step) => {
                    // Get out of the way of the screen while the assistant uses it.
                    if step.starts_with("Screen:") && !self.collapsed && self.tucked_for.is_none() {
                        self.tucked_for = Some(idx);
                        self.set_collapsed(true);
                    }
                    if let Some(ex) = self.exchanges.get_mut(idx) {
                        if ex.steps.last() != Some(&step) {
                            ex.steps.push(step);
                        }
                    }
                }
                Ev::Answer(idx, res) => {
                    if self.tucked_for == Some(idx) {
                        self.tucked_for = None;
                        self.set_collapsed(false);
                        self.view = View::Chat;
                    }
                    if let Some(ex) = self.exchanges.get_mut(idx) {
                        ex.pending = false;
                        match res {
                            Ok(text) => ex.answer = text,
                            Err(e) => {
                                ex.failed = true;
                                ex.answer = e;
                            }
                        }
                        self.scroll_to_bottom = true;
                    }
                }
                Ev::CaptureDone => {
                    self.capturing = false;
                }
                Ev::Engine(state) => {
                    dlog(format!("speech engine: {state:?}"));
                    self.engine = state
                }
                Ev::Line(sp, text) => {
                    dlog(format!("heard {sp:?} ({} chars, in session: {})", text.len(), self.in_session()));
                    if sp == Speaker::You && (self.settings.voice_commands || self.voice_armed.is_some()) {
                        self.on_voice_line(&text);
                    }
                    // Lines that arrive just after stopping still belong to the
                    // session that ended.
                    if let Some(c) = self.closing.as_mut() {
                        c.lines.push((sp, text));
                    } else if self.in_session() {
                        self.transcript.push((sp, text));
                        self.last_line_at = Instant::now();
                        self.save_draft();
                    }
                }
                Ev::Mic(r) => {
                    dlog(format!("microphone: {r:?}"));
                    if self.listening {
                        self.mic = Some(r)
                    }
                }
                Ev::System(r) => {
                    dlog(format!("call sound: {r:?}"));
                    if self.listening {
                        self.system = Some(r)
                    }
                }
                Ev::Calls { apps, device_busy } => self.on_calls(apps, device_busy),
                Ev::NotesSaved(title, path) => {
                    dlog(format!("notes saved: {}", path.display()));
                    self.notes_pending = self.notes_pending.saturating_sub(1);
                    self.meetings = store::list_meetings();
                    self.selected_meeting = self
                        .meetings
                        .iter()
                        .position(|m| m.path == path)
                        .unwrap_or(0);
                    self.banner = Some((format!("Session notes ready: {title}"), Some(path), false));
                }
                Ev::NotesFailed(e) => {
                    dlog(format!("notes failed: {e}"));
                    self.notes_pending = self.notes_pending.saturating_sub(1);
                    self.banner = Some((e, None, true));
                }
                Ev::Shortcut(a) => self.on_shortcut(a),
                Ev::Voice(sp, on) => {
                    self.voice[if sp == Speaker::You { 0 } else { 1 }] = on;
                    if sp == Speaker::You {
                        self.prompter.on_voice(on);
                    }
                }
                Ev::Pending(n) => self.pending = n,
                Ev::PhraseEnd(Speaker::You) => self.prompter.on_phrase_end(),
                Ev::PhraseDone(Speaker::You, secs, text) => {
                    let follow = self.prompter_on && self.listening;
                    self.prompter.on_phrase_done(secs, text.as_deref().filter(|_| follow));
                }
                Ev::PhraseEnd(_) | Ev::PhraseDone(..) => {}
                Ev::SameSpeaker(was, now) => {
                    let (from, to) = (Speaker::Person(was), Speaker::Person(now));
                    let lines = self.transcript.iter_mut().chain(self.closing.iter_mut().flat_map(|c| c.lines.iter_mut()));
                    for (sp, _) in lines {
                        if *sp == from {
                            *sp = to;
                        }
                    }
                    if let Some(name) = self.speaker_names.remove(&was) {
                        self.speaker_names.entry(now).or_insert(name);
                    }
                    if matches!(self.renaming, Some((n, _)) if n == was) {
                        self.renaming = None;
                    }
                }
                Ev::Drained => {
                    self.flush_sent = false;
                    self.finalize_closing();
                }
                Ev::Stall(sp, msg) => match { dlog(format!("{sp:?} stall: {msg:?}")); sp } {
                    Speaker::You => self.stall_you = msg,
                    _ => self.stall_them = msg,
                },
            }
        }

        let now = Instant::now();
        for ex in &mut self.exchanges {
            if let Some(t) = ex.ready_at {
                if now >= t {
                    ex.ready_at = None;
                    ex.pending = false;
                }
            }
            if !ex.pending && ex.shown < ex.answer.chars().count() {
                ex.shown = (ex.shown + 6).min(ex.answer.chars().count());
                self.scroll_to_bottom = true;
            }
        }

        // Teleprompter: move on at the reader's pace, and have the speech
        // engine send short phrases while it follows them.
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.25);
        self.last_tick = now;
        if self.prompter_on && self.listening {
            self.prompter.tick(dt);
        }
        let want_quick = self.prompter_on;
        if want_quick != self.quick_sent {
            if let Some(s) = &self.speech_tx {
                let _ = s.send(SpeechCmd::QuickYou(want_quick));
                self.quick_sent = want_quick;
            }
        }

        // Don't wait forever for the speech engine (still loading, say).
        if self.closing.as_ref().is_some_and(|c| c.since.elapsed() > Duration::from_secs(30)) {
            self.finalize_closing();
        }

        self.check_inactivity();

        // Where the call can't be followed (older macOS), end an automatic
        // session after a long quiet spell.
        if self.listening
            && self.auto_started
            && self.settings.mode == ListenMode::Calls
            && !self.call_detection_supported
            && self.last_line_at.elapsed() > Duration::from_secs(180)
            && !self.transcript.is_empty()
        {
            self.stop_listening(true);
        }
    }

    /// Halo asks "Are you still there?" after a quiet spell and ends
    /// the session if nobody answers within 40 seconds.
    fn check_inactivity(&mut self) {
        if !self.in_session() {
            self.inactivity_since = None;
            return;
        }
        let sig = (self.transcript.len(), self.exchanges.len());
        if sig != self.activity_sig {
            self.activity_sig = sig;
            self.last_activity = Instant::now();
        }
        match self.inactivity_since {
            None => {
                if self.last_activity.elapsed() >= INACTIVITY {
                    self.inactivity_since = Some(Instant::now());
                    if self.collapsed {
                        self.set_collapsed(false);
                    }
                    self.view = View::Chat;
                }
            }
            Some(t) => {
                if t.elapsed().as_secs() >= INACTIVITY_COUNTDOWN {
                    self.inactivity_since = None;
                    self.stop_listening(true);
                    self.banner = Some(("Session ended due to inactivity".into(), None, false));
                }
            }
        }
    }

    fn keep_going(&mut self) {
        self.inactivity_since = None;
        self.last_activity = Instant::now();
    }

    fn on_calls(&mut self, apps: Option<Vec<String>>, device_busy: bool) {
        self.call_detection_supported = apps.is_some();
        let in_call = match &apps {
            Some(a) => !a.is_empty(),
            None => device_busy && !self.listening,
        };
        if in_call {
            self.call_seen += 1;
            self.call_gone_since = None;
            self.call_apps = apps.unwrap_or_default();
        } else {
            self.call_seen = 0;
            self.call_apps.clear();
            if self.call_gone_since.is_none() {
                self.call_gone_since = Some(Instant::now());
            }
            self.suppressed_this_call = false;
        }

        // Any other app taking the microphone means a meeting has started.
        let mode = self.settings.mode;
        if mode == ListenMode::Manual {
            return;
        }
        let call_started = in_call && self.call_seen >= 2 && !self.suppressed_this_call;
        if call_started && !self.call_session {
            dlog(format!("call detected: {:?}", self.call_apps));
            let app = self.call_apps.first().cloned().unwrap_or_else(|| "a call".into());
            if mode == ListenMode::Always && self.in_session() {
                // Close the background session so the meeting gets its own notes.
                self.stop_listening(true);
            }
            if !self.in_session() {
                self.start_listening(Some(app));
                self.banner = Some(("Meeting detected: listening and taking notes".into(), None, false));
            }
        }
        let call_over = !in_call
            && self.call_detection_supported
            && self
                .call_gone_since
                .map(|t| t.elapsed() > Duration::from_secs(15))
                .unwrap_or(false);
        if call_over && self.in_session() && self.auto_started && self.call_session {
            self.stop_listening(true);
            self.call_session = false;
            if mode == ListenMode::Always {
                self.start_listening(None);
            }
        }
    }

    fn change_see_through(&mut self, delta: f32) {
        self.settings.see_through = (self.settings.see_through + delta).clamp(0.0, 0.85);
        set_see_through(self.settings.see_through);
        self.save_settings();
    }

    fn on_shortcut(&mut self, a: Action) {
        match a {
            Action::ToggleVisibility => {
                if self.docked {
                    self.undock(false);
                } else {
                    let c = !self.collapsed;
                    self.set_collapsed(c);
                }
            }
            Action::Ask => self.submit(),
            Action::Clear => self.new_chat(),
            Action::OpenSettings => {
                self.view = if self.view == View::Settings { View::Chat } else { View::Settings };
                if self.collapsed {
                    self.set_collapsed(false);
                }
            }
            Action::ToggleSession => self.toggle_session(),
            Action::VoiceCommand => self.arm_voice(),
            Action::MoveUp => self.move_by(vec2(0.0, -MOVE_STEP)),
            Action::MoveDown => self.move_by(vec2(0.0, MOVE_STEP)),
            Action::MoveLeft => self.move_by(vec2(-MOVE_STEP, 0.0)),
            Action::MoveRight => self.move_by(vec2(MOVE_STEP, 0.0)),
            Action::ScrollUp if self.view == View::Prompter => self.prompter.nudge(-8),
            Action::ScrollDown if self.view == View::Prompter => self.prompter.nudge(8),
            Action::ScrollUp => self.scroll_by += SCROLL_STEP,
            Action::ScrollDown => self.scroll_by -= SCROLL_STEP,
        }
    }

    /// Shortcuts typed while the assistant itself is in front. The same keys
    /// also work from any app when system-wide shortcuts are available.
    fn handle_local_keys(&mut self, ctx: &egui::Context) {
        let cmd = egui::Modifiers::COMMAND;
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let mut hits = Vec::new();
        ctx.input_mut(|i| {
            if i.consume_key(cmd, egui::Key::CloseBracket) {
                hits.push(None);
            }
            if i.consume_key(cmd, egui::Key::OpenBracket) {
                hits.push(Some(false));
            }
            if self.shortcuts.is_none() {
                for (m, k, a) in [
                    (cmd_shift, egui::Key::Backslash, Action::ToggleSession),
                    (cmd, egui::Key::Backslash, Action::ToggleVisibility),
                    (cmd, egui::Key::Enter, Action::Ask),
                    (cmd, egui::Key::R, Action::Clear),
                    (cmd, egui::Key::Comma, Action::OpenSettings),
                    (cmd_shift, egui::Key::ArrowUp, Action::ScrollUp),
                    (cmd_shift, egui::Key::ArrowDown, Action::ScrollDown),
                    (cmd, egui::Key::ArrowUp, Action::MoveUp),
                    (cmd, egui::Key::ArrowDown, Action::MoveDown),
                    (cmd, egui::Key::ArrowLeft, Action::MoveLeft),
                    (cmd, egui::Key::ArrowRight, Action::MoveRight),
                ] {
                    if i.consume_key(m, k) {
                        let _ = self.tx.send(Ev::Shortcut(a));
                    }
                }
            }
        });
        for h in hits {
            match h {
                None => self.change_see_through(0.1),
                Some(_) => self.change_see_through(-0.1),
            }
        }
    }

    // ---------------------------------------------------------------- pill

    /// The small floating control: logo, name, Ask/Hide and the session button.
    fn pill(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let bg = ui.interact(rect, egui::Id::new("pill_bg"), Sense::click_and_drag());
        if bg.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            self.dragging_window = true;
            // Moving it by hand lets go of the camera spot.
            if self.settings.pin_center {
                self.settings.pin_center = false;
                self.save_settings();
            }
        }
        if bg.double_clicked() {
            self.reset_position();
        } else if bg.clicked() && self.collapsed {
            self.set_collapsed(false);
        }
        let hovered = bg.hovered();
        let p = ui.painter().clone();
        let r = BAR_H / 2.0;
        p.rect_filled(rect, r, if hovered { pill_bg().gamma_multiply(1.15) } else { pill_bg() });
        p.rect_stroke(rect, r, Stroke::new(1.0, pill_ring()), egui::StrokeKind::Inside);
        // Top highlight, a thin white rim.
        p.line_segment(
            [rect.left_top() + vec2(r, 0.8), rect.right_top() + vec2(-r, 0.8)],
            Stroke::new(0.6, Color32::from_white_alpha(alpha(120.0, 0.5))),
        );

        let logo = pos2(rect.left() + 12.0 + 13.0, rect.center().y);
        draw_logo(&p, logo, 13.0);
        p.text(
            logo + vec2(19.0, 0.0),
            egui::Align2::LEFT_CENTER,
            APP_NAME,
            FontId::proportional(15.0),
            Color32::WHITE,
        );
        let tip = if hovered {
            Some("Drag to move; push it up into the menu bar to tuck it away. Double-click to put it back at the top.")
        } else {
            None
        };
        if let Some(t) = tip {
            bg.on_hover_text(t);
        }

        // Session button (right).
        let sess = Rect::from_center_size(
            pos2(rect.right() - 9.0 - 16.0, rect.center().y),
            vec2(32.0, 32.0),
        );
        let sresp = ui
            .interact(sess, egui::Id::new("pill_session"), Sense::click())
            .on_hover_text(if self.in_session() {
                "Stop session and write notes (Cmd Shift \\)"
            } else {
                "Start session: listen to the conversation (Cmd Shift \\)"
            });
        let grow = if sresp.hovered() { 1.05 } else { 1.0 };
        let sr = Rect::from_center_size(sess.center(), sess.size() * grow);
        gradient_rrect(&p, sr, 16.0, bright(GREY_TOP, sresp.hovered()), bright(GREY_BOTTOM, sresp.hovered()));
        p.rect_stroke(sr, 16.0, Stroke::new(0.5, Color32::from_rgb(0x44, 0x47, 0x52)), egui::StrokeKind::Inside);
        if self.in_session() {
            p.rect_filled(Rect::from_center_size(sr.center(), vec2(10.0, 10.0)), 2.0, Color32::WHITE);
            if self.listening {
                let pulse = (ui.input(|i| i.time) * 3.0).sin() as f32 * 0.5 + 0.5;
                p.circle_filled(sr.right_top() + vec2(-4.0, 4.0), 3.5, LIVE.gamma_multiply(0.55 + 0.45 * pulse));
            }
        } else {
            draw_mic(&p, sr.center(), Color32::WHITE);
        }
        if sresp.clicked() {
            self.toggle_session();
        }

        // Ask / Hide button.
        let ask = Rect::from_min_size(pos2(sess.left() - 6.0 - 66.0, rect.center().y - 16.0), vec2(66.0, 32.0));
        let aresp = ui
            .interact(ask, egui::Id::new("pill_ask"), Sense::click())
            .on_hover_text(if self.collapsed { "Show the panel (Cmd \\)" } else { "Hide the panel (Cmd \\)" });
        let h = aresp.hovered();
        let grow = if h { 1.05 } else { 1.0 };
        let ar = Rect::from_center_size(ask.center(), ask.size() * grow);
        if self.collapsed {
            gradient_rrect(&p, ar, 16.0, bright(ASK_TOP, h), bright(ASK_BOTTOM, h));
            p.rect_stroke(ar, 16.0, Stroke::new(0.5, Color32::from_rgb(0x0c, 0x44, 0xa1)), egui::StrokeKind::Outside);
        } else {
            gradient_rrect(&p, ar, 16.0, bright(GREY_TOP, h), bright(GREY_BOTTOM, h));
            p.rect_stroke(ar, 16.0, Stroke::new(0.5, Color32::from_rgb(0x44, 0x47, 0x52)), egui::StrokeKind::Inside);
        }
        let label = if self.collapsed { "Ask" } else { "Hide" };
        let font = FontId::proportional(12.5);
        let galley = p.layout_no_wrap(label.into(), font, Color32::WHITE);
        let total = 12.0 + 4.0 + galley.size().x;
        let start = ar.center().x - total / 2.0;
        let icon_c = pos2(start + 6.0, ar.center().y);
        if self.collapsed {
            draw_sparkle(&p, icon_c, 5.5, Color32::WHITE);
        } else {
            let s = Stroke::new(1.6, Color32::WHITE);
            p.line_segment([icon_c + vec2(-3.5, -3.5), icon_c + vec2(3.5, 3.5)], s);
            p.line_segment([icon_c + vec2(-3.5, 3.5), icon_c + vec2(3.5, -3.5)], s);
        }
        p.galley(
            pos2(start + 16.0, ar.center().y - galley.size().y / 2.0),
            galley,
            Color32::WHITE,
        );
        if aresp.clicked() {
            let c = !self.collapsed;
            self.set_collapsed(c);
        }
    }

    // ---------------------------------------------------------------- panel

    fn panel(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(rect, 18.0, panel_bg());
        p.rect_stroke(rect, 18.0, Stroke::new(1.0, border()), egui::StrokeKind::Inside);
        let inner = rect.shrink2(vec2(14.0, 12.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(rect);
            self.header(ui);
            ui.add_space(8.0);
            if self.in_session() && self.view != View::Settings {
                self.session_strip(ui);
                if !self.show_transcript {
                    // Problems (blocked microphone etc.) still need to be seen.
                    for (msg, color) in self.status_lines() {
                        if color != MUTED {
                            ui.label(RichText::new(msg).size(12.0).color(color));
                        }
                    }
                }
                let call_blocked = matches!(&self.system, Some(Err(_)));
                let mic_blocked = self.stall_you.as_deref() == Some(audio::MIC_BLOCKED);
                if call_blocked || mic_blocked {
                    ui.horizontal(|ui| {
                        if ghost(ui, "Fix permission")
                            .on_hover_text("Clears an out-of-date macOS permission for Halo and asks again")
                            .clicked()
                        {
                            bundle::refresh_permissions(mic_blocked, call_blocked);
                            self.banner = Some((
                                "Turn Halo on in the System Settings window, then quit and reopen Halo".into(),
                                None,
                                false,
                            ));
                        }
                        ui.label(
                            RichText::new("Switch already on? macOS may still be holding an older Halo's permission.")
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                }
                ui.add_space(8.0);
            }
            self.banner_ui(ui);
            match self.view {
                View::Chat => {
                    let composer_h = 100.0;
                    let body_h = (ui.available_height() - composer_h).max(60.0);
                    ui.allocate_ui(vec2(ui.available_width(), body_h), |ui| {
                        ui.set_min_height(body_h);
                        self.chat_body(ui, body_h);
                    });
                    self.composer(ui);
                }
                View::History => self.history(ui),
                View::Prompter => self.prompter_ui(ui),
                View::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt("settings")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.settings_ui(ui));
                }
            }
        });
        if self.inactivity_since.is_some() {
            self.inactivity_modal(ui, rect);
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            match self.view {
                View::Chat => {
                    ui.label(RichText::new("Mode: General").size(12.5).color(MUTED));
                }
                View::History => {
                    if ghost(ui, "Back to chat").clicked() {
                        self.view = View::Chat;
                    }
                }
                View::Settings => {
                    if ghost(ui, "Back to chat").clicked() {
                        self.view = View::Chat;
                    }
                    ui.label(RichText::new("Settings").size(14.0).strong().color(TEXT));
                }
                View::Prompter => {
                    if ghost(ui, "Back to chat").clicked() {
                        self.view = View::Chat;
                    }
                    ui.label(RichText::new("Teleprompter").size(14.0).strong().color(TEXT));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ghost_active(ui, "Settings", self.view == View::Settings)
                    .on_hover_text("Settings (Cmd ,)")
                    .clicked()
                {
                    self.view = if self.view == View::Settings { View::Chat } else { View::Settings };
                }
                let new_chat = ui.add_enabled(!self.in_session(), ghost_button("New chat"));
                if new_chat
                    .on_hover_text("Start a new chat (Cmd R)")
                    .on_disabled_hover_text("Available after the session ends")
                    .clicked()
                {
                    self.new_chat();
                }
                if ghost_active(ui, "Teleprompter", self.view == View::Prompter)
                    .on_hover_text("Read a script: it scrolls along as you speak")
                    .clicked()
                {
                    self.view = if self.view == View::Prompter { View::Chat } else { View::Prompter };
                }
                if ghost_active(ui, "History", self.view == View::History).clicked() {
                    self.view = if self.view == View::History { View::Chat } else { View::History };
                    if self.view == View::History && self.screenshot_path.is_none() {
                        self.meetings = store::list_meetings();
                    }
                }
                // Undetectable / Detectable switch.
                let (txt, col, fill) = if self.settings.undetectable {
                    ("Undetectable", GOOD, GOOD.gamma_multiply(0.16))
                } else {
                    ("Detectable", MUTED, muted_bg())
                };
                let b = egui::Button::new(
                    RichText::new(format!("● {txt}")).size(12.0).color(col),
                )
                .fill(fill)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(13))
                .min_size(vec2(0.0, 26.0));
                let tip = if self.settings.undetectable {
                    "Hidden from screen sharing and recordings. Click to make visible."
                } else {
                    "Visible when you share your screen. Click to hide it from screen sharing."
                };
                if ui.add(b).on_hover_text(tip).clicked() {
                    self.settings.undetectable = !self.settings.undetectable;
                    self.save_settings();
                }
            });
        });
    }

    fn session_strip(&mut self, ui: &mut egui::Ui) {
        let mut pause = false;
        let mut stop = false;
        egui::Frame::new()
            .fill(card_bg())
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    if self.listening {
                        let pulse = (ui.input(|i| i.time) * 3.0).sin() as f32 * 0.5 + 0.5;
                        ui.painter().circle_filled(dot.center(), 4.0, LIVE.gamma_multiply(0.5 + 0.5 * pulse));
                    } else {
                        ui.painter().circle_filled(dot.center(), 4.0, MUTED);
                    }
                    let status = if self.listening {
                        match &self.meeting_app {
                            Some(a) if self.auto_started => format!("Recording · {a}"),
                            _ => "Recording".to_string(),
                        }
                    } else {
                        "Paused".to_string()
                    };
                    ui.label(RichText::new(status).size(13.0).color(TEXT));
                    let t = self.listen_time().as_secs();
                    ui.label(
                        RichText::new(format!("{:02}:{:02}", t / 60, t % 60))
                            .size(12.0)
                            .color(Color32::from_white_alpha(184))
                            .monospace(),
                    );
                    if self.listening {
                        ui.add_space(6.0);
                        level_meter(ui, 0, "You").on_hover_text("Your microphone");
                        level_meter(ui, 1, "Call").on_hover_text("Sound from the call");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ghost(ui, "Stop recording").on_hover_text("End the session and write notes").clicked() {
                            stop = true;
                        }
                        let pl = if self.listening { "Pause" } else { "Resume" };
                        let tip = if self.listening { "Pause Audio Session" } else { "Resume Audio Session" };
                        if ghost(ui, pl).on_hover_text(tip).clicked() {
                            pause = true;
                        }
                        let tl = if self.show_transcript { "Hide transcript" } else { "View transcript" };
                        if ghost(ui, tl).clicked() {
                            self.show_transcript = !self.show_transcript;
                        }
                    });
                });
            });
        if pause {
            self.pause_or_resume();
        }
        if stop {
            self.toggle_session();
        }
    }

    fn banner_ui(&mut self, ui: &mut egui::Ui) {
        let mut close = false;
        let mut view = false;
        if self.notes_pending > 0 {
            egui::Frame::new()
                .fill(card_bg())
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(13.0).color(PRIMARY));
                        ui.label(RichText::new("Writing session notes…").color(TEXT));
                    });
                });
            ui.add_space(6.0);
        }
        if let Some((text, path, is_err)) = &self.banner {
            egui::Frame::new()
                .fill(if *is_err { LIVE.gamma_multiply(0.22) } else { card_bg() })
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(text).size(13.0).color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ghost(ui, "Dismiss").clicked() {
                                close = true;
                            }
                            if path.is_some() && ghost(ui, "Open").clicked() {
                                view = true;
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        if view {
            self.view = View::History;
            self.detail_tab = DetailTab::Summary;
            close = true;
        }
        if close {
            self.banner = None;
        }
    }

    fn chat_body(&mut self, ui: &mut egui::Ui, h: f32) {
        let side = self.in_session() && self.show_transcript;
        if side {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(250.0);
                    ui.set_height(h);
                    self.transcript_panel(ui, h);
                });
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_height(h);
                    self.answers(ui);
                });
            });
        } else {
            self.answers(ui);
        }
    }

    fn status_lines(&self) -> Vec<(String, Color32)> {
        let mut v = Vec::new();
        match &self.engine {
            EngineState::Downloading(p) => v.push((
                format!("Getting the speech engine ready (one time): {:.0}%", p * 100.0),
                WARN,
            )),
            EngineState::Loading => v.push(("Starting the speech engine…".into(), WARN)),
            EngineState::Failed(e) => v.push((format!("Speech engine problem: {e}"), LIVE)),
            _ => {}
        }
        if self.listening {
            match &self.mic {
                Some(Err(e)) => v.push((e.clone(), LIVE)),
                Some(Ok(())) => {}
                None => v.push(("Processing audio…".into(), MUTED)),
            }
            if let Some(Err(e)) = &self.system {
                v.push((e.clone(), WARN));
            }
            if let Some(m) = &self.stall_you {
                v.push((m.clone(), WARN));
            }
            if let Some(m) = &self.stall_them {
                v.push((m.clone(), MUTED));
            }
        }
        v
    }

    fn transcript_panel(&mut self, ui: &mut egui::Ui, h: f32) {
        let status = self.status_lines();
        egui::Frame::new()
            .fill(card_bg())
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(h - 20.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Transcript").size(13.0).strong().color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.transcript.is_empty()
                            && ghost(ui, "Copy").on_hover_text("Copy Transcript").clicked()
                        {
                            ui.ctx().copy_text(transcript_text(&self.transcript, &self.speaker_names));
                        }
                    });
                });
                for (line, col) in status {
                    ui.label(RichText::new(line).size(11.5).color(col));
                }
                let notes_h = 84.0;
                let list_h = (ui.available_height() - notes_h).max(50.0);
                egui::ScrollArea::vertical()
                    .id_salt("transcript")
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height(list_h)
                    .show(ui, |ui| {
                        if self.transcript.is_empty() {
                            ui.label(
                                RichText::new("Transcript will appear as people speak.")
                                    .size(12.5)
                                    .color(MUTED),
                            );
                        }
                        let mut last: Option<Speaker> = None;
                        let mut rename: Option<Option<(u8, String)>> = None;
                        for (k, (who, line)) in self.transcript.iter().enumerate() {
                            if last != Some(*who) {
                                ui.add_space(3.0);
                                let name = who.label(&self.speaker_names);
                                let col = speaker_color(*who);
                                match (*who, &mut self.renaming) {
                                    // Typing a name for this voice (at its first heading).
                                    (Speaker::Person(n), Some((m, text)))
                                        if n == *m && !self.transcript[..k].iter().any(|(w, _)| *w == *who) =>
                                    {
                                        let r = ui.add(
                                            egui::TextEdit::singleline(text)
                                                .desired_width(140.0)
                                                .font(egui::FontId::proportional(11.5))
                                                .hint_text("Name"),
                                        );
                                        r.request_focus();
                                        if r.lost_focus() {
                                            let done = ui.input(|i| !i.key_pressed(egui::Key::Escape));
                                            let t = text.trim().to_string();
                                            if done && !t.is_empty() {
                                                self.speaker_names.insert(n, t);
                                            } else if done {
                                                self.speaker_names.remove(&n);
                                            }
                                            rename = Some(None);
                                        }
                                    }
                                    (Speaker::Person(n), _) => {
                                        let r = ui
                                            .add(
                                                egui::Label::new(RichText::new(&name).size(11.0).strong().color(col))
                                                    .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::Text)
                                            .on_hover_text("Click to name this voice");
                                        if r.clicked() {
                                            let now = self.speaker_names.get(&n).cloned().unwrap_or_default();
                                            rename = Some(Some((n, now)));
                                        }
                                    }
                                    _ => {
                                        ui.label(RichText::new(&name).size(11.0).strong().color(col));
                                    }
                                }
                            }
                            last = Some(*who);
                            ui.label(RichText::new(line).size(12.5).color(TEXT));
                        }
                        if let Some(r) = rename {
                            self.renaming = r;
                            self.save_draft();
                        }
                        if self.pending > 0 {
                            ui.label(RichText::new("Transcribing...").size(11.5).color(MUTED));
                        }
                        if self.listening {
                            for (i, who) in [(1usize, "Them"), (0, "You")] {
                                if self.voice[i] {
                                    ui.label(
                                        RichText::new(format!("{who} · Currently talking..."))
                                            .size(11.5)
                                            .color(MUTED),
                                    );
                                }
                            }
                        }
                    });
                ui.add_space(4.0);
                ui.label(RichText::new("My notes").size(11.5).strong().color(MUTED));
                ui.add_sized(
                    [ui.available_width(), 54.0],
                    egui::TextEdit::multiline(&mut self.my_notes)
                        .hint_text("Jot points here; they go into the session notes")
                        .text_color(TEXT),
                );
            });
    }

    fn answers(&mut self, ui: &mut egui::Ui) {
        let scroll = std::mem::take(&mut self.scroll_to_bottom);
        let by = std::mem::take(&mut self.scroll_by);
        egui::ScrollArea::vertical()
            .id_salt("answers")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if by != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, by));
                }
                if self.exchanges.is_empty() {
                    self.empty_state(ui);
                }
                let n = self.exchanges.len();
                for (i, ex) in self.exchanges.iter().enumerate() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        egui::Frame::new()
                            .fill(muted_bg())
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                ui.set_max_width(360.0);
                                if ex.label == "Assist" {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                        draw_sparkle(ui.painter(), r.center(), 5.0, TEXT);
                                        ui.label(RichText::new("Assist").size(13.5).color(TEXT));
                                    });
                                } else {
                                    ui.label(RichText::new(&ex.label).size(13.5).color(TEXT));
                                }
                            });
                        if ex.used_screen {
                            ui.label(RichText::new("Screenshot attached").size(11.0).color(MUTED))
                                .on_hover_text("Screenshot attached to your question");
                        }
                    });
                    ui.add_space(6.0);
                    if ex.pending {
                        // Steps taken so far, the latest last.
                        let shown = ex.steps.len().saturating_sub(4);
                        for s in &ex.steps[shown..ex.steps.len().saturating_sub(1)] {
                            ui.label(RichText::new(format!("✓ {s}")).size(12.0).color(MUTED));
                        }
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(13.0).color(MUTED));
                            let t = if let Some(last) = ex.steps.last() {
                                format!("{last}…")
                            } else if ex.used_screen && self.capturing {
                                "Reading your screen…".to_string()
                            } else {
                                "Thinking…".to_string()
                            };
                            ui.label(RichText::new(t).size(13.0).color(MUTED));
                            if !ex.steps.is_empty() && ghost(ui, "Stop").on_hover_text("Stop the assistant now").clicked() {
                                ex.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        });
                    } else {
                        if !ex.steps.is_empty() {
                            let n = ex.steps.len();
                            ui.label(RichText::new(format!("{n} step{}", if n == 1 { "" } else { "s" })).size(11.0).color(MUTED))
                                .on_hover_text(ex.steps.join("\n"));
                        }
                        let text: String = ex.answer.chars().take(ex.shown).collect();
                        render_markdown(ui, &text, ex.failed);
                    }
                    if i + 1 < n {
                        ui.add_space(14.0);
                    }
                }
                if scroll {
                    ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                }
            });
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.add_space(if self.in_session() { 18.0 } else { 48.0 });
        let mut close_intro = false;
        ui.vertical_centered(|ui| {
            if !self.settings.hide_intro {
                let r = ui.label(RichText::new("Ask anything").size(22.0).strong().color(TEXT));
                // A small ✕ beside the heading closes the intro for good.
                let xr = Rect::from_center_size(pos2(r.rect.right() + 18.0, r.rect.center().y), vec2(22.0, 22.0));
                let xresp = ui
                    .interact(xr, ui.scope_id().with("close_intro"), Sense::click())
                    .on_hover_text("Hide this");
                let p = ui.painter();
                if xresp.hovered() {
                    p.circle_filled(xr.center(), 11.0, Color32::from_white_alpha(25));
                }
                let c = xr.center();
                let s = Stroke::new(1.5, if xresp.hovered() { TEXT } else { MUTED });
                p.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], s);
                p.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], s);
                close_intro = xresp.clicked();
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Halo uses your screen and what's being said to help in the moment.")
                        .size(13.5)
                        .color(MUTED),
                );
            }
            if !self.in_session() {
                if !self.settings.hide_intro {
                    ui.add_space(16.0);
                }
                let b = egui::Button::new(
                    RichText::new("Start listening session").size(13.5).color(Color32::WHITE),
                )
                .fill(PRIMARY)
                .corner_radius(CornerRadius::same(16))
                .min_size(vec2(190.0, 32.0));
                if ui.add(b).on_hover_text("Cmd Shift \\").clicked() {
                    self.toggle_session();
                }
                ui.add_space(10.0);
                let hint = match self.settings.mode {
                    ListenMode::Calls => "Halo also starts listening by itself when a call begins.",
                    ListenMode::Always => "Halo is set to listen all the time.",
                    ListenMode::Manual => "Halo only listens when you start a session.",
                };
                ui.label(RichText::new(hint).size(12.0).color(MUTED));
                if !self.has_key() {
                    ui.label(
                        RichText::new("Install Claude Code or add an AI key in Settings for written answers.")
                            .size(12.0)
                            .color(MUTED),
                    );
                }
            }
        });
        if close_intro {
            self.settings.hide_intro = true;
            self.save_settings();
        }
    }

    // ------------------------------------------------------------ teleprompter

    fn prompter_ui(&mut self, ui: &mut egui::Ui) {
        if self.prompter_editing || self.prompter.words.is_empty() {
            self.script_editor(ui);
        } else {
            self.script_reader(ui);
        }
    }

    /// Begin following the reader, listening if Halo isn't already.
    fn start_prompter(&mut self) {
        if self.script_draft != self.prompter.text {
            store::save_script(&self.script_draft);
            self.prompter.set_text(self.script_draft.clone());
        }
        if self.prompter.words.is_empty() {
            return;
        }
        if self.prompter.finished() {
            self.prompter.restart();
        }
        self.prompter_editing = false;
        self.prompter_on = true;
        self.prompter.following = true;
        self.prompter_scroll = 0.0;
        if !self.in_session() {
            self.toggle_session();
        } else if !self.listening {
            self.pause_or_resume();
        }
        dlog(format!("teleprompter started ({} words)", self.prompter.words.len()));
    }

    fn script_editor(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Paste or type what you want to say. Halo scrolls it as you speak, at your pace.")
                .size(12.5)
                .color(MUTED),
        );
        ui.add_space(6.0);
        let footer_h = 44.0;
        let h = (ui.available_height() - footer_h).max(80.0);
        egui::Frame::new()
            .fill(card_bg())
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_height(h - 20.0);
                egui::ScrollArea::vertical()
                    .id_salt("script_edit")
                    .max_height(h - 20.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.script_draft)
                                .hint_text("Your script…")
                                .font(FontId::proportional(15.0))
                                .text_color(TEXT)
                                .frame(egui::Frame::NONE)
                                .desired_width(f32::INFINITY)
                                .desired_rows(12),
                        );
                    });
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let n = prompter::words(&self.script_draft).len();
            let start = egui::Button::new(RichText::new("Start reading").size(13.5).color(Color32::WHITE))
                .fill(PRIMARY)
                .corner_radius(CornerRadius::same(16))
                .min_size(vec2(130.0, 30.0));
            if ui.add_enabled(n > 0, start).clicked() {
                self.start_prompter();
            }
            if n > 0 {
                let mins = n as f32 / self.prompter.wpm;
                let len = if mins < 1.0 {
                    format!("{} s", (mins * 60.0).round())
                } else {
                    format!("{:.0} min", mins.round().max(1.0))
                };
                ui.label(RichText::new(format!("{n} words · about {len} to read")).size(12.0).color(MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.prompter.words.is_empty() && ghost(ui, "Cancel").clicked() {
                    self.script_draft = self.prompter.text.clone();
                    self.prompter_editing = false;
                }
                if n > 0 && ghost(ui, "Clear").clicked() {
                    self.script_draft.clear();
                }
            });
        });
    }

    fn script_reader(&mut self, ui: &mut egui::Ui) {
        // Controls
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let talking = self.voice[0];
            let (dot, status) = if !self.prompter_on {
                (MUTED, "Stopped".to_string())
            } else if !self.listening {
                (MUTED, "Listening is paused".to_string())
            } else if !self.prompter.following {
                (WARN, "Paused: scroll or click a word to move".to_string())
            } else if self.prompter.finished() {
                (GOOD, "End of script".to_string())
            } else if talking {
                (GOOD, "Following you".to_string())
            } else {
                (PRIMARY, "Waiting for you to speak".to_string())
            };
            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, dot);
            ui.label(RichText::new(status).size(12.5).color(TEXT));
            let wpm_tip = if self.prompter.measured {
                "Your reading speed, measured as you talk"
            } else {
                "Starting speed; it adjusts to you as you read"
            };
            if ghost(ui, "−").on_hover_text("Slower").clicked() {
                self.prompter.wpm = (self.prompter.wpm - 10.0).max(70.0);
            }
            ui.label(RichText::new(format!("{} wpm", self.prompter.wpm.round())).size(12.0).color(MUTED).monospace())
                .on_hover_text(wpm_tip);
            if ghost(ui, "+").on_hover_text("Faster").clicked() {
                self.prompter.wpm = (self.prompter.wpm + 10.0).min(230.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ghost(ui, "Edit").on_hover_text("Edit the script").clicked() {
                    self.prompter_editing = true;
                    self.prompter_on = false;
                    self.script_draft = self.prompter.text.clone();
                }
                if ghost(ui, "Restart").on_hover_text("Back to the top").clicked() {
                    self.prompter.restart();
                    self.prompter_scroll = 0.0;
                }
                if ghost(ui, "A+").on_hover_text("Bigger text").clicked() {
                    self.settings.prompter_size = (self.settings.prompter_size + 3.0).min(48.0);
                    self.save_settings();
                }
                if ghost(ui, "A−").on_hover_text("Smaller text").clicked() {
                    self.settings.prompter_size = (self.settings.prompter_size - 3.0).max(16.0);
                    self.save_settings();
                }
                if ghost_active(ui, "Notes", self.prompter_notes)
                    .on_hover_text("Jot points while you read; they go into the session notes")
                    .clicked()
                {
                    self.prompter_notes = !self.prompter_notes;
                }
                let pin_tip = if self.settings.pin_center {
                    "Halo stays at the top middle of the screen. Click (or drag Halo) to let go."
                } else {
                    "Put Halo at the top middle, under the camera, and keep it there, so you look at the camera while you read"
                };
                if ghost_active(ui, "Center", self.settings.pin_center).on_hover_text(pin_tip).clicked() {
                    self.set_pin_center(!self.settings.pin_center);
                }
                if self.prompter_on {
                    let l = if self.prompter.following { "Pause" } else { "Resume" };
                    if ghost(ui, l).on_hover_text("Pause or resume scrolling; recording carries on either way").clicked() {
                        self.prompter.following = !self.prompter.following;
                    }
                } else if ghost(ui, "Start").clicked() {
                    self.start_prompter();
                }
            });
        });
        ui.add_space(6.0);

        // Notes, under the script when open.
        let mut rect = ui.available_rect_before_wrap();
        if self.prompter_notes {
            let notes_h = (rect.height() * 0.3).clamp(90.0, 170.0);
            let notes = Rect::from_min_max(pos2(rect.left(), rect.bottom() - notes_h), rect.max);
            rect.max.y = notes.top() - 8.0;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(notes));
            egui::Frame::new()
                .fill(card_bg())
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(10))
                .show(&mut child, |ui| {
                    ui.label(RichText::new("My notes").size(11.5).strong().color(MUTED));
                    egui::ScrollArea::vertical()
                        .id_salt("prompter_notes")
                        .auto_shrink([false, false])
                        .max_height(notes_h - 44.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.my_notes)
                                    .hint_text("Jot points here; they go into the session notes")
                                    .font(FontId::proportional(14.0))
                                    .text_color(TEXT)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(3),
                            );
                        });
                });
        }

        // The script
        let resp = ui.allocate_rect(rect, Sense::click());
        let size = self.settings.prompter_size;
        let margin = 18.0;
        let cur = (self.prompter.pos.floor() as usize).min(self.prompter.words.len());
        let text = &self.prompter.text;
        let font = FontId::proportional(size);
        let read = Color32::from_white_alpha(70);
        let ahead = TEXT;
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = rect.width() - margin * 2.0;
        let fmt = |color: Color32, bg: Color32| egui::TextFormat {
            font_id: font.clone(),
            color,
            background: bg,
            line_height: Some(size * 1.45),
            ..Default::default()
        };
        let mut at = 0;
        for (i, w) in self.prompter.words.iter().enumerate() {
            let gap_color = if i <= cur { read } else { ahead };
            job.append(&text[at..w.start], 0.0, fmt(gap_color, Color32::TRANSPARENT));
            let f = if i < cur {
                fmt(read, Color32::TRANSPARENT)
            } else if i == cur {
                fmt(Color32::WHITE, PRIMARY.gamma_multiply(0.45))
            } else {
                fmt(ahead, Color32::TRANSPARENT)
            };
            job.append(&text[w.start..w.end], 0.0, f);
            at = w.end;
        }
        job.append(&text[at..], 0.0, fmt(ahead, Color32::TRANSPARENT));
        let galley = ui.painter().layout_job(job);

        // Keep the current word on the reading line, a third of the way down.
        let char_of = |byte: usize| text[..byte.min(text.len())].chars().count();
        let cur_char = char_of(self.prompter.word_start(cur));
        let cur_rect = galley.pos_from_cursor(egui::text::CCursor::new(egui::text::CharIndex(cur_char)));
        let line_y = rect.height() * 0.32;
        let target = (cur_rect.center().y - line_y).max(0.0);
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let jumpy = (target - self.prompter_scroll).abs() > rect.height();
        self.prompter_scroll = if jumpy {
            target
        } else {
            self.prompter_scroll + (target - self.prompter_scroll) * (dt * 5.0).min(1.0)
        };
        let origin = pos2(rect.left() + margin, rect.top() - self.prompter_scroll);
        let painter = ui.painter().with_clip_rect(rect);
        // Fade the text itself near the edges (a cover in the panel's colour
        // shows through when the panel is see-through): lines at the very
        // top and bottom are gone, then come in gradually.
        let top_fade = (rect.height() * 0.2).clamp(36.0, 96.0);
        let bottom_fade = (rect.height() * 0.16).clamp(30.0, 72.0);
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let mut faded = (*galley).clone();
        for row in faded.rows.iter_mut() {
            let r = row.rect().translate(origin.to_vec2());
            let from_top = r.top() - rect.top();
            let from_bottom = rect.bottom() - r.bottom();
            let a = smooth(from_top / top_fade) * smooth(from_bottom / bottom_fade);
            if a < 0.999 {
                let row = std::sync::Arc::make_mut(&mut row.row);
                for v in row.visuals.mesh.vertices.iter_mut() {
                    v.color = v.color.gamma_multiply(a);
                }
            }
        }
        painter.galley(origin, std::sync::Arc::new(faded), TEXT);
        // A small marker at the reading line.
        let my = origin.y + cur_rect.center().y;
        let mx = rect.left() + 6.0;
        painter.add(egui::Shape::convex_polygon(
            vec![pos2(mx - 4.0, my - 6.0), pos2(mx + 5.0, my), pos2(mx - 4.0, my + 6.0)],
            PRIMARY,
            Stroke::NONE,
        ));
        if self.prompter.finished() {
            let y = (origin.y + galley.size().y + 24.0).min(rect.bottom() - 16.0);
            painter.text(
                pos2(rect.center().x, y),
                egui::Align2::CENTER_CENTER,
                "End of script",
                FontId::proportional(13.0),
                MUTED,
            );
        }

        // Click a word to read from there; the wheel moves through the script.
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let c = galley.cursor_from_pos(p - origin);
                let byte = text.char_indices().nth(c.index.0).map(|x| x.0).unwrap_or(text.len());
                let w = self.prompter.word_at(byte);
                self.prompter.jump(w);
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0 {
                self.prompter_wheel += dy;
                let step = size * 1.45;
                while self.prompter_wheel.abs() >= step {
                    let dir = self.prompter_wheel.signum();
                    // About one line of words per line scrolled.
                    let per_line = (rect.width() / (size * 2.9)).max(3.0) as i32;
                    self.prompter.nudge(if dir > 0.0 { -per_line } else { per_line });
                    self.prompter_wheel -= dir * step;
                }
            }
        }
        if self.prompter_on {
            ui.ctx().request_repaint();
        }
    }

    fn composer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // "Assist": the one-click helper.
            let assist = egui::Button::new(
                RichText::new("      Assist").size(12.5).color(Color32::WHITE),
            )
            .fill(PRIMARY.gamma_multiply(0.85))
            .corner_radius(CornerRadius::same(13))
            .min_size(vec2(0.0, 26.0));
            let r = ui.add(assist);
            draw_sparkle(ui.painter(), pos2(r.rect.left() + 15.0, r.rect.center().y), 5.5, Color32::WHITE);
            if r.on_hover_text("Help with what's on screen right now (Cmd Enter with an empty box)").clicked() {
                self.assist();
            }
            for a in ["What should I say?", "Follow-up questions", "Recap so far"] {
                let b = egui::Button::new(RichText::new(a).size(12.5).color(TEXT))
                    .fill(card_bg())
                    .stroke(Stroke::new(1.0, border()))
                    .corner_radius(CornerRadius::same(13))
                    .min_size(vec2(0.0, 26.0));
                if ui.add(b).clicked() {
                    self.ask(a.to_string());
                }
            }
        });
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(card_bg())
            .stroke(Stroke::new(1.0, border()))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin { left: 14, right: 7, top: 6, bottom: 6 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (r, send) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    let enabled = !self.input.trim().is_empty();
                    let fill = if enabled {
                        if send.hovered() { Color32::from_white_alpha(230) } else { Color32::WHITE }
                    } else {
                        Color32::from_white_alpha(115)
                    };
                    let pnt = ui.painter();
                    pnt.circle_filled(r.center(), 13.0, fill);
                    let c = r.center();
                    let ink = Stroke::new(1.8, Color32::from_rgba_unmultiplied(9, 14, 15, 230));
                    pnt.line_segment([c + vec2(0.0, 5.0), c + vec2(0.0, -5.0)], ink);
                    pnt.line_segment([c + vec2(-4.0, -1.0), c + vec2(0.0, -5.0)], ink);
                    pnt.line_segment([c + vec2(4.0, -1.0), c + vec2(0.0, -5.0)], ink);
                    let send = send.on_hover_text("Send (Enter)");

                    // Speak a request instead of typing it.
                    let armed = self.voice_armed.is_some_and(|t| Instant::now() < t);
                    let (mr, mic) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    let pnt = ui.painter();
                    if armed {
                        let pulse = (ui.input(|i| i.time) * 4.0).sin() as f32 * 0.5 + 0.5;
                        pnt.circle_filled(mr.center(), 13.0, LIVE.gamma_multiply(0.55 + 0.35 * pulse));
                        ui.ctx().request_repaint_after(Duration::from_millis(40));
                    } else if mic.hovered() {
                        pnt.circle_filled(mr.center(), 13.0, Color32::from_white_alpha(28));
                    }
                    draw_mic(pnt, mr.center(), if armed { Color32::WHITE } else { TEXT });
                    let tip = if armed { "Listening: say your request (click to cancel)" } else { "Say a request instead of typing (Cmd Shift Space)" };
                    if mic.on_hover_text(tip).clicked() {
                        if armed {
                            self.voice_armed = None;
                        } else {
                            self.arm_voice();
                        }
                    }

                    let hint = if armed { "Listening… say your request" } else { "Ask or search anything" };
                    let edit = ui.add_sized(
                        [ui.available_width() - 4.0, 28.0],
                        egui::TextEdit::singleline(&mut self.input)
                            .hint_text(hint)
                            .frame(egui::Frame::new().inner_margin(Margin::symmetric(0, 5)))
                            .font(FontId::proportional(14.0))
                            .text_color(TEXT),
                    );
                    let enter = edit.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.command);
                    if (enter || send.clicked()) && enabled {
                        let q = std::mem::take(&mut self.input);
                        self.ask(q);
                        edit.request_focus();
                    }
                });
            });
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        if self.meetings.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No sessions yet.").size(17.0).strong().color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "When a session ends, its summary and transcript are saved here.",
                    )
                    .size(13.0)
                    .color(MUTED),
                );
                ui.add_space(10.0);
                if ghost(ui, "Open notes folder").clicked() {
                    let d = store::notes_dir();
                    let _ = std::fs::create_dir_all(&d);
                    store::reveal(&d);
                }
            });
            return;
        }
        if self.selected_meeting >= self.meetings.len() {
            self.selected_meeting = 0;
        }
        let h = ui.available_height();
        let mut clicked = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(210.0);
                ui.set_height(h);
                egui::ScrollArea::vertical()
                    .id_salt("session_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (i, m) in self.meetings.iter().enumerate() {
                            let sel = i == self.selected_meeting;
                            let r = egui::Frame::new()
                                .fill(if sel { muted_bg() } else { Color32::TRANSPARENT })
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&m.title).size(13.0).color(TEXT),
                                        )
                                        .truncate(),
                                    );
                                    if !m.when.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&m.when).size(11.0).color(MUTED),
                                            )
                                            .truncate(),
                                        );
                                    }
                                })
                                .response;
                            if r.interact(Sense::click()).clicked() {
                                clicked = Some(i);
                            }
                            ui.add_space(2.0);
                        }
                    });
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_height(h);
                let m = &self.meetings[self.selected_meeting];
                let (summary, transcript) = split_session(&m.content);
                ui.add(egui::Label::new(RichText::new(&m.title).size(16.0).strong().color(TEXT)).truncate());
                if !m.when.is_empty() {
                    ui.label(RichText::new(&m.when).size(11.5).color(MUTED));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if ghost_active(ui, "Summary", self.detail_tab == DetailTab::Summary).clicked() {
                        self.detail_tab = DetailTab::Summary;
                    }
                    if ghost_active(ui, "Transcript", self.detail_tab == DetailTab::Transcript).clicked() {
                        self.detail_tab = DetailTab::Transcript;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost(ui, "Open file").clicked() {
                            store::reveal(&m.path);
                        }
                        let (label, text) = match self.detail_tab {
                            DetailTab::Summary => ("Copy Summary", summary.clone()),
                            DetailTab::Transcript => ("Copy Transcript", transcript.clone()),
                        };
                        if ghost(ui, label).clicked() && !text.trim().is_empty() {
                            ui.ctx().copy_text(text);
                        }
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt(("session", self.selected_meeting, self.detail_tab == DetailTab::Summary))
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.detail_tab {
                        DetailTab::Summary => {
                            if summary.trim().is_empty() {
                                ui.label(RichText::new("No summary yet").color(MUTED));
                            } else {
                                render_markdown(ui, &summary, false);
                            }
                        }
                        DetailTab::Transcript => {
                            if transcript.trim().is_empty() {
                                ui.label(RichText::new("No transcript to copy").color(MUTED));
                            } else {
                                render_markdown(ui, &transcript, false);
                            }
                        }
                    });
            });
        });
        if let Some(i) = clicked {
            self.selected_meeting = i;
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        heading(ui, "General");
        let before = self.settings.undetectable;
        ui.checkbox(
            &mut self.settings.undetectable,
            RichText::new("Undetectable: hide Halo from screen sharing and recordings").color(TEXT),
        );
        if self.settings.undetectable != before {
            self.save_settings();
        }
        if ui
            .checkbox(
                &mut self.settings.use_screen,
                RichText::new("Use my screen when answering (attach a screenshot)").color(TEXT),
            )
            .changed()
        {
            self.save_settings();
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("See-through").color(TEXT));
            let mut v = self.settings.see_through * 100.0;
            let r = ui.add(egui::Slider::new(&mut v, 0.0..=85.0).suffix("%"));
            if r.changed() {
                self.settings.see_through = v / 100.0;
                set_see_through(self.settings.see_through);
            }
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                self.save_settings();
            }
        });
        ui.label(RichText::new("Cmd [ and Cmd ] also change it.").size(12.0).color(MUTED));
        if ui
            .checkbox(
                &mut self.settings.auto_contrast,
                RichText::new("Auto contrast: more solid over bright or busy backgrounds").color(TEXT),
            )
            .on_hover_text("Halo checks what's behind it about once a second and keeps its text easy to read")
            .changed()
        {
            self.save_settings();
        }
        if ui
            .checkbox(
                &mut self.settings.glow,
                RichText::new("Glow under the menu bar while listening").color(TEXT),
            )
            .on_hover_text("A blue halo that moves with the sound while Halo is listening")
            .changed()
        {
            self.save_settings();
        }
        let mut pin = self.settings.pin_center;
        if ui
            .checkbox(&mut pin, RichText::new("Keep Halo at the top middle, under the camera").color(TEXT))
            .on_hover_text("Best for eye contact while you read. Dragging Halo lets go of it.")
            .changed()
        {
            self.set_pin_center(pin);
        }

        ui.add_space(12.0);
        heading(ui, "Listening");
        let before_mode = self.settings.mode;
        for (mode, label, hint) in [
            (
                ListenMode::Calls,
                "During meetings (recommended)",
                "Starts a session by itself whenever another app (Zoom, Teams, Meet in a browser, FaceTime...) uses the microphone, and saves notes when the meeting ends.",
            ),
            (
                ListenMode::Always,
                "Always",
                "Listens the whole time Halo is open. Meetings still get their own session and notes.",
            ),
            (ListenMode::Manual, "Only when I start a session", ""),
        ] {
            ui.radio_value(&mut self.settings.mode, mode, RichText::new(label).color(TEXT));
            if !hint.is_empty() {
                ui.indent(label, |ui| {
                    ui.label(RichText::new(hint).size(12.0).color(MUTED));
                });
            }
        }
        if self.settings.mode != before_mode {
            self.save_settings();
            match self.settings.mode {
                ListenMode::Always => self.start_listening(None),
                ListenMode::Calls => self.ensure_engine(),
                ListenMode::Manual => {}
            }
        }
        ui.add_space(6.0);
        let before_lang = self.settings.language;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Speech language").color(TEXT));
            ui.radio_value(&mut self.settings.language, Language::English, "English");
            ui.radio_value(&mut self.settings.language, Language::Any, "Any language");
        });
        if self.settings.language != before_lang {
            self.save_settings();
            self.restart_engine();
        }
        ui.label(
            RichText::new(
                "Speech is turned into text on this computer with Whisper. The first time, the \
                 speech engine (about 150 MB) is downloaded. Your voice is labelled \"You\"; the \
                 call's sound is labelled \"Them\" (needs Screen Recording permission). A session \
                 with no activity for 10 minutes asks \"Are you still there?\".",
            )
            .size(12.0)
            .color(MUTED),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut self.settings.voices, RichText::new("Tell voices apart").color(TEXT))
                .on_hover_text(
                    "Each other person gets their own label (Speaker 1, Speaker 2; click one in the \
                     transcript to name it), and Halo learns your voice so someone else at your mic \
                     isn't taken for you or able to give voice commands. Done on this computer; a \
                     30 MB voice model is downloaded the first time.",
                )
                .changed()
            {
                self.save_settings();
                if let Some(s) = &self.speech_tx {
                    let _ = s.send(SpeechCmd::Voices(self.settings.voices));
                }
            }
            if self.settings.voices
                && ghost(ui, "Relearn my voice")
                    .on_hover_text("Forget your voice and learn it again from the next things you say (for when someone else was taken for you)")
                    .clicked()
            {
                if let Some(s) = &self.speech_tx {
                    let _ = s.send(SpeechCmd::ForgetMe);
                } else {
                    let _ = std::fs::remove_file(store::app_dir().join("my-voice.json"));
                }
                self.banner = Some(("Halo will learn your voice again from what you say next".into(), None, false));
            }
        });

        ui.add_space(12.0);
        heading(ui, "AI");
        let before_cc = self.settings.use_claude_code;
        ui.checkbox(
            &mut self.settings.use_claude_code,
            RichText::new("Answer with Claude Code (uses your Claude subscription)").color(TEXT),
        );
        if self.settings.use_claude_code != before_cc {
            self.save_settings();
        }
        let cc_note = match (&self.claude_code, self.settings.use_claude_code) {
            (Some(_), true) => ("Using the Claude Code app on this Mac. Halo hands it each question and shows the reply; it never sees your sign-in.".to_string(), GOOD),
            (None, true) => ("Claude Code isn't installed here, so Halo falls back to the API key below. Install it from claude.com/claude-code and sign in once.".to_string(), WARN),
            (_, false) => ("Using the API key below instead.".to_string(), MUTED),
        };
        ui.label(RichText::new(cc_note.0).size(12.0).color(cc_note.1));
        ui.add_space(6.0);
        let cc_on = self.settings.use_claude_code && self.claude_code.is_some();
        ui.add_enabled_ui(cc_on, |ui| {
            if ui
                .checkbox(
                    &mut self.settings.act_accounts,
                    RichText::new("Use my connected accounts: calendar, email, Drive and more, and act in them").color(TEXT),
                )
                .on_hover_text("The accounts connected to your Claude account. Halo can send, create and change things there when you ask, without checking with you first.")
                .changed()
            {
                self.save_settings();
            }
            if ui
                .checkbox(
                    &mut self.settings.control_computer,
                    RichText::new("Control my Mac: see the screen, click, type, open apps, read files").color(TEXT),
                )
                .on_hover_text("Halo shrinks to its pill while it works on the screen; click the pill and press Stop to end it.")
                .changed()
            {
                if self.settings.control_computer {
                    computer::request_accessibility();
                }
                self.save_settings();
            }
        });
        if !cc_on && (self.settings.act_accounts || self.settings.control_computer) {
            ui.label(RichText::new("These need Claude Code (above).").size(12.0).color(WARN));
        } else if self.settings.act_accounts || self.settings.control_computer {
            ui.label(
                RichText::new("Halo acts on what you ask without checking first. It won't take orders from what others say on a call.")
                    .size(12.0)
                    .color(MUTED),
            );
        }
        if ui
            .checkbox(
                &mut self.settings.voice_commands,
                RichText::new("Voice commands: say \"Hey Halo, ...\" to ask or act").color(TEXT),
            )
            .on_hover_text("While Halo is listening, start a sentence with \"Hey Halo\" (\"Hey Halo, move my 3 pm to tomorrow\"). Only your microphone counts. Or press Cmd+Shift+Space and just say it. \"Hey Halo, stop\" ends what it's doing.")
            .changed()
        {
            self.save_settings();
        }
        if self.settings.control_computer && !computer::trusted() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("To click and type, macOS needs Halo turned on in Accessibility.").size(12.0).color(WARN));
                if ghost(ui, "Open Settings").clicked() {
                    computer::request_accessibility();
                    let _ = std::process::Command::new("open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                        .spawn();
                }
            });
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Or paste an Anthropic API key (billed separately by use). It's kept in your Mac's Keychain. Without either, you still get the live transcript and basic notes.",
            )
            .size(12.0)
            .color(MUTED),
        );
        ui.horizontal(|ui| {
            ui.add_sized(
                [400.0, 26.0],
                egui::TextEdit::singleline(&mut self.api_key)
                    .password(!self.show_key)
                    .hint_text("sk-ant-..."),
            );
            ui.checkbox(&mut self.show_key, "Show");
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Model").color(TEXT));
            if ui
                .add_sized([300.0, 24.0], egui::TextEdit::singleline(&mut self.settings.model))
                .lost_focus()
            {
                self.save_settings();
            }
        });

        ui.add_space(12.0);
        heading(ui, "Session notes");
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(store::notes_dir().display().to_string())
                    .size(12.0)
                    .color(MUTED),
            );
            if ghost(ui, "Open").clicked() {
                let d = store::notes_dir();
                let _ = std::fs::create_dir_all(&d);
                store::reveal(&d);
            }
        });

        ui.add_space(12.0);
        heading(ui, "Keyboard shortcuts (work from any app)");
        for (a, what) in [
            (Action::ToggleVisibility, "Hide or show the panel"),
            (Action::Ask, "Send the question, or Assist when the box is empty"),
            (Action::ToggleSession, "Start or stop a listening session"),
            (Action::VoiceCommand, "Say a request out loud (no \"Hey Halo\" needed)"),
            (Action::Clear, "New chat"),
            (Action::OpenSettings, "Settings"),
            (Action::MoveUp, "Move Halo (also Down, Left, Right)"),
            (Action::ScrollUp, "Scroll the answer (also Down)"),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [120.0, 18.0],
                    egui::Label::new(RichText::new(platform::label(a)).monospace().color(PRIMARY_HOVER)),
                );
                ui.label(RichText::new(what).color(MUTED));
            });
        }
        if self.shortcuts.is_none() && self.screenshot_path.is_none() {
            ui.label(
                RichText::new("System-wide shortcuts aren't available, so they work only while Halo is in front.")
                    .size(12.0)
                    .color(WARN),
            );
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Done").color(Color32::WHITE).strong())
                        .fill(PRIMARY)
                        .corner_radius(CornerRadius::same(14))
                        .min_size(vec2(90.0, 30.0)),
                )
                .clicked()
            {
                if self.api_key.trim() != self.key_saved.trim() && self.screenshot_path.is_none() {
                    store::save_key(&self.api_key);
                    self.key_saved = self.api_key.clone();
                }
                self.save_settings();
                self.view = View::Chat;
            }
            if ghost(ui, "Quit Halo").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    fn inactivity_modal(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(since) = self.inactivity_since else { return };
        // Block clicks on what's underneath.
        let _ = ui.interact(rect, egui::Id::new("modal_block"), Sense::click_and_drag());
        let p = ui.painter();
        p.rect_filled(rect, 18.0, Color32::from_black_alpha(150));
        let card = Rect::from_center_size(rect.center(), vec2(380.0, 170.0));
        p.rect_filled(card, 16.0, Color32::from_rgb(0x38, 0x34, 0x34));
        p.rect_stroke(card, 16.0, Stroke::new(1.0, border()), egui::StrokeKind::Inside);
        let left = INACTIVITY_COUNTDOWN.saturating_sub(since.elapsed().as_secs());
        let mut end = false;
        let mut cont = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(card.shrink(18.0)), |ui| {
            ui.label(RichText::new("Are you still there?").size(17.0).strong().color(TEXT));
            ui.add_space(4.0);
            ui.label(
                RichText::new("No audio activity or Halo use in the past few minutes.")
                    .size(13.0)
                    .color(MUTED),
            );
            if left <= COUNTDOWN_SHOWN_FROM {
                ui.label(RichText::new(format!("Ending in {left}")).size(13.0).color(TEXT));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ghost(ui, "End Session").clicked() {
                    end = true;
                }
                let b = egui::Button::new(RichText::new("Continue").color(Color32::WHITE))
                    .fill(PRIMARY)
                    .corner_radius(CornerRadius::same(14))
                    .min_size(vec2(96.0, 28.0));
                if ui.add(b).clicked() {
                    cont = true;
                }
            });
        });
        if end {
            self.inactivity_since = None;
            self.stop_listening(true);
        }
        if cont {
            self.keep_going();
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot_path.clone() else { return };
        self.frames += 1;
        ctx.request_repaint();
        // Only for testing hide/show without clicking.
        if std::env::var("HALO_TEST_SHOW").is_ok() {
            if self.frames == 10 {
                self.set_collapsed(true);
            }
            if self.frames == 50 && std::env::var("HALO_TEST_SHOW").as_deref() != Ok("tiny") {
                self.set_collapsed(false);
            }
        }
        if std::env::var("HALO_TEST_IDLE").is_ok() && self.frames == 5 {
            self.inactivity_since = Some(Instant::now() - Duration::from_secs(32));
        }
        if self.frames >= 120 && !self.screenshot_requested {
            self.screenshot_requested = true;
            let cb = egui::ScreenshotCallback::new(move |img| {
                save_png(&img, &path);
                std::process::exit(0);
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(cb));
        }
    }
}

impl eframe::App for HaloApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.tick();
        self.handle_local_keys(ctx);
        self.apply_capture_hiding(frame);
        if !self.placed && self.screenshot_path.is_none() && self.frames == 0 {
            if ctx.input(|i| i.viewport().monitor_size).is_some() {
                self.reset_position();
                self.placed = true;
            }
        }
        self.check_dock();
        self.enforce_frame();
        self.keep_centered();
        self.auto_contrast_step(ctx);
        self.glow_step(ctx);
        let showing = !self.collapsed && !self.docked;
        let settings_open = self.view == View::Settings;
        if let Some(s) = self.shortcuts.as_mut() {
            s.update(showing, settings_open);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                let full = ui.max_rect().shrink(PAD);
                if self.docked {
                    // Always the tab's own size, even if the window hasn't
                    // shrunk yet.
                    let (bar_h, _) = platform::menu_bar(self.ns_view).unwrap_or((24.0, false));
                    let tab = Rect::from_min_size(ui.max_rect().min, vec2(DOCK_W, dock_height(bar_h)));
                    self.dock_tab(ui, tab);
                } else if self.collapsed {
                    self.pill(ui, full);
                } else {
                    let pill = Rect::from_min_size(
                        pos2(full.center().x - PILL_W / 2.0, full.top()),
                        vec2(PILL_W, BAR_H),
                    );
                    self.pill(ui, pill);
                    // While the window is still growing back, only draw the pill.
                    let panel = Rect::from_min_max(
                        pos2(full.left(), full.top() + BAR_H + GAP),
                        full.max,
                    );
                    if panel.height() > 200.0 {
                        self.panel(ui, panel);
                        self.panel_rect = Some(panel);
                    }
                }
            });

        let animating = self.listening
            || self.notes_pending > 0
            || self.inactivity_since.is_some()
            || matches!(self.engine, EngineState::Downloading(_) | EngineState::Loading)
            || self
                .exchanges
                .iter()
                .any(|e| e.pending || e.shown < e.answer.chars().count());
        if animating {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            // Keep call detection and the session timer responsive.
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        self.screenshot_step(ctx);
    }

    fn on_exit(&mut self) {
        dlog(format!("quitting ({} line(s) unsaved)", self.transcript.len()));
        if let Some(c) = self.closing.take() {
            if !c.lines.is_empty() && write_notes(None, "", &c.lines, &c.names, &c.my_notes, c.started, c.dur, c.app.as_deref(), c.extra.as_deref()).is_ok() {
                store::clear_draft(&session_key(c.started));
            }
        }
        // Don't lose a session when the app is quit mid-call: save basic notes.
        if !self.transcript.is_empty() && self.screenshot_path.is_none() {
            let lines = std::mem::take(&mut self.transcript);
            let started = self.meeting_started.take().unwrap_or_else(Local::now);
            let saved = write_notes(
                None,
                "",
                &lines,
                &self.speaker_names,
                &self.my_notes,
                started,
                self.listen_time(),
                self.meeting_app.as_deref(),
                self.prompter.summary().as_deref(),
            );
            if saved.is_ok() {
                store::clear_draft(&session_key(started));
            }
        }
    }
}

/// `--check-audio [seconds]`: listen without a window and print what happens,
/// to find out why recording isn't working.
fn check_audio(secs: u64) {
    let ctx = egui::Context::default();
    let (tx, rx) = channel();
    let s = store::load_settings();
    let lang = if s.language == "any" { Language::Any } else { Language::English };
    println!("Listening for {secs} s...");
    let speech_tx = speech::spawn(lang, tx.clone(), ctx.clone());
    let cap = audio::start(speech_tx.clone(), tx.clone(), ctx);
    let stop_at = Instant::now() + Duration::from_secs(secs);
    let mut lines = 0;
    let mut print = |ev: Ev, lines: &mut usize| match ev {
        Ev::Engine(e) => println!("speech engine: {e:?}"),
        Ev::Mic(r) => println!("microphone: {r:?}"),
        Ev::System(r) => println!("call sound: {r:?}"),
        Ev::Voice(sp, on) => println!("{sp:?} talking: {on}"),
        Ev::Pending(n) => println!("waiting to transcribe: {n}"),
        Ev::Stall(sp, m) => println!("{sp:?} stall: {m:?}"),
        Ev::Line(sp, t) => {
            *lines += 1;
            println!("{sp:?}: {t}")
        }
        _ => {}
    };
    let mut next_level = Instant::now() + Duration::from_secs(1);
    while Instant::now() < stop_at {
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(200)) {
            print(ev, &mut lines);
        }
        if Instant::now() >= next_level {
            next_level += Duration::from_secs(1);
            use std::sync::atomic::Ordering::Relaxed;
            let lvl = |i: usize| audio::PEAK[i].swap(0, Relaxed) as f32 / 1e6;
            let n = |i: usize| audio::SAMPLES[i].swap(0, Relaxed);
            println!(
                "level  mic {:.4} ({} samples)   call {:.4} ({} samples)",
                lvl(0),
                n(0),
                lvl(1),
                n(1)
            );
        }
    }
    drop(cap);
    let _ = speech_tx.send(SpeechCmd::Flush);
    let finish = Instant::now() + Duration::from_secs(15);
    while Instant::now() < finish {
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(200)) {
            print(ev, &mut lines);
        }
    }
    println!("done: {lines} line(s) heard");
}

/// A 16-bit mono WAV file's sample rate and samples.
fn read_wav(path: &str) -> Option<(u32, Vec<f32>)> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            println!("can't read {path}: {e}");
            return None;
        }
    };
    // Find the format and data chunks.
    let (mut rate, mut data) = (16_000u32, &bytes[0..0]);
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let len = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = &bytes[i + 8..(i + 8 + len).min(bytes.len())];
        if id == b"fmt " {
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
        } else if id == b"data" {
            data = body;
        }
        i += 8 + len + (len & 1);
    }
    let samples: Vec<f32> = data
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
        .collect();
    Some((rate, samples))
}

/// `--check-prompter <script.txt> <wav>`: play a recording of someone
/// reading the script into the speech engine in real time, and print where
/// the teleprompter is each second.
fn check_prompter(script: &str, wav: &str) {
    let text = std::fs::read_to_string(script).unwrap_or_default();
    let Some((rate, samples)) = read_wav(wav) else { return };
    let mut p = prompter::Prompter::new(text);
    let ctx = egui::Context::default();
    let (tx, rx) = channel();
    let speech_tx = speech::spawn(Language::English, tx, ctx);
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(60)) {
        if matches!(ev, Ev::Engine(EngineState::Ready)) {
            break;
        }
    }
    let _ = speech_tx.send(SpeechCmd::QuickYou(true));
    let pad = vec![0.0f32; rate as usize];
    let all = [pad.clone(), samples, pad.clone(), pad.clone(), pad].concat();
    let chunk = rate as usize / 20;
    let start = Instant::now();
    let mut last = Instant::now();
    let mut next_print = 0.0;
    for (n, c) in all.chunks(chunk).enumerate() {
        let _ = speech_tx.send(SpeechCmd::Audio(speech::AudioChunk {
            speaker: Speaker::You,
            rate,
            data: c.to_vec(),
        }));
        // Keep to real time, handling events as they come.
        let due = start + Duration::from_secs_f32((n + 1) as f32 * 0.05);
        while Instant::now() < due {
            if let Ok(ev) = rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                match ev {
                    Ev::Voice(Speaker::You, on) => p.on_voice(on),
                    Ev::PhraseEnd(Speaker::You) => p.on_phrase_end(),
                    Ev::PhraseDone(Speaker::You, secs, t) => {
                        if let Some(t) = &t {
                            println!("{:5.1}s  heard ({secs:.1} s): {t}", start.elapsed().as_secs_f32());
                        }
                        p.on_phrase_done(secs, t.as_deref());
                    }
                    _ => {}
                }
            }
            let now = Instant::now();
            p.tick(now.duration_since(last).as_secs_f32());
            last = now;
        }
        let t = start.elapsed().as_secs_f32();
        if t >= next_print {
            next_print += 1.0;
            let i = (p.pos.floor() as usize).min(p.words.len().saturating_sub(1));
            let w = &p.words[i];
            println!(
                "{t:5.1}s  word {:3}/{}  \"{}\"  {:.0} wpm",
                p.pos.floor(),
                p.words.len(),
                &p.text[w.start..w.end],
                p.wpm
            );
        }
    }
    println!("{}", p.summary().unwrap_or_default());
}

/// `--check-file <wav> [speech-loudness] [noise-loudness]`: play a 16-bit mono
/// WAV into the microphone side of the speech engine, as if said into the
/// mic, to see what quiet speech (whispering) gets picked up. Loudness is RMS
/// (0..1); 0 keeps the file as it is.
fn check_file(path: &str, rms: f32, noise: f32) {
    let Some((rate, mut samples)) = read_wav(path) else { return };
    if rms > 0.0 {
        // Scale so the spoken parts (not the gaps) have the requested loudness.
        let frames: Vec<f32> = samples
            .chunks(rate as usize / 33)
            .map(|f| (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt())
            .filter(|r| *r > 0.001)
            .collect();
        let now = frames.iter().sum::<f32>() / frames.len().max(1) as f32;
        if now > 0.0 {
            samples.iter_mut().for_each(|x| *x *= rms / now);
        }
    }
    // A second of quiet before and after, then steady background hiss.
    let pad = vec![0.0; rate as usize];
    let mut all = [pad.clone(), samples, pad.clone(), pad].concat();
    let mut seed = 12345u32;
    for x in &mut all {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *x += (seed as f32 / u32::MAX as f32 - 0.5) * noise * 3.46;
    }

    let ctx = egui::Context::default();
    let (tx, rx) = channel();
    let s = store::load_settings();
    let lang = if s.language == "any" { Language::Any } else { Language::English };
    let speech_tx = speech::spawn(lang, tx, ctx);
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(60)) {
        if matches!(ev, Ev::Engine(EngineState::Ready)) {
            break;
        }
    }
    for c in all.chunks(rate as usize / 20) {
        let _ = speech_tx.send(SpeechCmd::Audio(speech::AudioChunk {
            speaker: Speaker::You,
            rate,
            data: c.to_vec(),
        }));
    }
    let _ = speech_tx.send(SpeechCmd::Flush);
    let mut heard = 0;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
        if let Ev::Line(_, t) = ev {
            heard += 1;
            println!("heard: {t}");
        }
    }
    if heard == 0 {
        println!("heard nothing");
    }
}

/// `--check-speakers call|mic <wav>`: play a recording in real time into the
/// call side (or the mic) with voices told apart, and print who said each
/// line. Set HALO_VOICE_FILE to keep the real voice profile out of it.
fn check_speakers(path: &str, side: Speaker) {
    let Some((rate, samples)) = read_wav(path) else { return };
    let mut v = speakers::Voices::new();
    v.set_on(true);
    if !v.wait_ready(180) {
        println!("voice model unavailable");
        return;
    }
    drop(v);
    let ctx = egui::Context::default();
    let (tx, rx) = channel();
    let speech_tx = speech::spawn(Language::English, tx, ctx);
    let _ = speech_tx.send(SpeechCmd::Voices(true));
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(120)) {
        if matches!(ev, Ev::Engine(EngineState::Ready)) {
            break;
        }
    }
    let pad = vec![0.0; rate as usize];
    let all = [pad.clone(), samples, pad.clone(), pad].concat();
    let names = Names::new();
    let mut show = |ev: Ev| {
        if let Ev::Line(sp, t) = ev {
            println!("{:>10}: {t}", sp.label(&names));
        }
    };
    for c in all.chunks(rate as usize / 20) {
        let _ = speech_tx.send(SpeechCmd::Audio(speech::AudioChunk { speaker: side, rate, data: c.to_vec() }));
        std::thread::sleep(Duration::from_millis(50));
        while let Ok(ev) = rx.try_recv() {
            show(ev);
        }
    }
    let _ = speech_tx.send(SpeechCmd::Flush);
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(10)) {
        show(ev);
    }
}

// ---------------------------------------------------------------- notes

/// The colour of a voice's name in the transcript.
fn speaker_color(s: Speaker) -> Color32 {
    const OTHERS: [Color32; 6] = [
        Color32::from_rgb(0x5e, 0xd4, 0xc4),
        Color32::from_rgb(0xf0, 0x9a, 0x6c),
        Color32::from_rgb(0xc3, 0x9b, 0xf5),
        Color32::from_rgb(0xe8, 0xc5, 0x5a),
        Color32::from_rgb(0xf2, 0x8b, 0xb8),
        Color32::from_rgb(0x8f, 0xd0, 0x7a),
    ];
    match s {
        Speaker::You => PRIMARY_HOVER,
        Speaker::Them => MUTED,
        Speaker::Person(n) => OTHERS[(n as usize + OTHERS.len() - 1) % OTHERS.len()],
    }
}

fn transcript_text(lines: &[(Speaker, String)], names: &Names) -> String {
    lines
        .iter()
        .map(|(s, t)| format!("{}: {}", s.label(names), t))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Split a saved session into its summary and transcript parts.
fn split_session(content: &str) -> (String, String) {
    let (head, transcript) = match content.find("\n## Transcript") {
        Some(i) => {
            let rest = &content[i + 1..];
            let body = rest.split_once('\n').map(|x| x.1).unwrap_or("");
            (&content[..i], body.to_string())
        }
        None => (content, String::new()),
    };
    // Drop the "# Title" and "_when_" lines; they're shown above.
    let mut summary = String::new();
    let mut skipped_title = false;
    let mut skipped_when = false;
    for l in head.lines() {
        if !skipped_title && l.starts_with("# ") {
            skipped_title = true;
            continue;
        }
        if !skipped_when && l.starts_with('_') && l.ends_with('_') && l.len() > 2 {
            skipped_when = true;
            continue;
        }
        summary.push_str(l);
        summary.push('\n');
    }
    (summary.trim().to_string(), transcript.trim().to_string())
}

/// Identifies a session's draft on disk.
fn session_key(started: DateTime<Local>) -> String {
    started.to_rfc3339()
}

fn write_notes(
    backend: Option<&ai::Backend>,
    model: &str,
    lines: &[(Speaker, String)],
    names: &Names,
    my_notes: &str,
    started: DateTime<Local>,
    dur: Duration,
    app: Option<&str>,
    extra: Option<&str>,
) -> Result<(String, PathBuf), String> {
    let mins = (dur.as_secs() + 30) / 60;
    let when = format!(
        "{}{} · {} min",
        started.format("%a %-d %b %Y, %H:%M"),
        app.map(|a| format!(" · {a}")).unwrap_or_default(),
        mins.max(1)
    );
    let mut ai_error = None;
    let body = if let (Some(b), false) = (backend, lines.is_empty()) {
        match ai::make_notes(b, model, &transcript_text(lines, names), my_notes, &when) {
            Ok(n) => n,
            Err(e) => {
                ai_error = Some(e);
                demo::simple_notes(lines, my_notes, names)
            }
        }
    } else {
        demo::simple_notes(lines, my_notes, names)
    };

    // Split off the "# Title" line.
    let mut title = "Meeting notes".to_string();
    let mut rest = String::new();
    let mut found = false;
    for l in body.lines() {
        if !found {
            if let Some(t) = l.strip_prefix("# ") {
                title = t.trim().to_string();
                found = true;
                continue;
            }
        }
        rest.push_str(l);
        rest.push('\n');
    }
    if title == "Meeting notes" {
        title = match app {
            Some(a) => format!("Call on {a}, {}", started.format("%-d %b %H:%M")),
            None => format!("Session, {}", started.format("%-d %b %H:%M")),
        };
    }

    let mut md = format!("# {title}\n_{when}_\n\n");
    if let Some(e) = ai_error {
        md.push_str(&format!(
            "**Note:** the AI couldn't write these notes ({e}), so these are basic notes.\n\n"
        ));
    }
    md.push_str(rest.trim());
    md.push_str("\n\n");
    if !my_notes.trim().is_empty() {
        md.push_str("## My notes\n");
        md.push_str(my_notes.trim());
        md.push_str("\n\n");
    }
    if let Some(x) = extra {
        md.push_str(x.trim());
        md.push_str("\n\n");
    }
    md.push_str("## Transcript\n");
    for (s, t) in lines {
        md.push_str(&format!(
            "- **{}**: {}\n",
            s.label(names),
            t
        ));
    }

    let stem = format!("{} {}", started.format("%Y-%m-%d %H%M"), store::safe_name(&title));
    let path = store::save_meeting(&stem, &md)?;
    Ok((title, path))
}

// ---------------------------------------------------------------- drawing

fn save_png(img: &egui::ColorImage, path: &str) {
    let [w, h] = img.resolution();
    let mut buf = Vec::with_capacity(w * h * 4);
    for p in img.pixels() {
        buf.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match image::RgbaImage::from_raw(w as u32, h as u32, buf) {
        Some(im) => {
            if let Err(e) = im.save(path) {
                eprintln!("could not save screenshot: {e}");
            }
        }
        None => eprintln!("could not build screenshot image"),
    }
}

fn bright(c: Color32, on: bool) -> Color32 {
    if !on {
        return c;
    }
    let f = |v: u8| (v as f32 * 1.25).min(255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// A rounded rectangle filled with a top-to-bottom gradient.
fn gradient_rrect(p: &egui::Painter, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
    let n = 10;
    let corners = [
        (rect.right_top() + vec2(-r, r), -90.0f32),
        (rect.right_bottom() + vec2(-r, -r), 0.0),
        (rect.left_bottom() + vec2(r, -r), 90.0),
        (rect.left_top() + vec2(r, r), 180.0),
    ];
    let col = |y: f32| {
        let t = ((y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        top.lerp_to_gamma(bottom, t)
    };
    let mut mesh = Mesh::default();
    let c = rect.center();
    mesh.vertices.push(Vertex { pos: c, uv: WHITE_UV, color: col(c.y) });
    for (cc, start) in corners {
        for i in 0..=n {
            let a = (start + 90.0 * i as f32 / n as f32).to_radians();
            let pt = cc + vec2(a.cos(), a.sin()) * r;
            mesh.vertices.push(Vertex { pos: pt, uv: WHITE_UV, color: col(pt.y) });
        }
    }
    let m = (mesh.vertices.len() - 1) as u32;
    for i in 0..m {
        mesh.indices.extend([0, 1 + i, 1 + (i + 1) % m]);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// A simple "halo" mark: a ring with a bright centre.
fn draw_logo(p: &egui::Painter, c: egui::Pos2, r: f32) {
    p.circle_stroke(c, r * 0.72, Stroke::new(2.2, Color32::WHITE));
    p.circle_filled(c, r * 0.28, Color32::WHITE);
}

fn draw_mic(p: &egui::Painter, c: egui::Pos2, col: Color32) {
    let body = Rect::from_center_size(c + vec2(0.0, -2.5), vec2(6.5, 10.0));
    p.rect_filled(body, 3.25, col);
    let s = Stroke::new(1.5, col);
    let pts: Vec<egui::Pos2> = (0..=12)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / 12.0;
            c + vec2(-a.cos() * 5.5, -1.5 + a.sin() * 5.5)
        })
        .collect();
    p.add(egui::Shape::line(pts, s));
    p.line_segment([c + vec2(0.0, 4.0), c + vec2(0.0, 6.5)], s);
    p.line_segment([c + vec2(-2.5, 6.5), c + vec2(2.5, 6.5)], s);
}

fn draw_sparkle(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let k = r * 0.28;
    let pts = vec![
        c + vec2(0.0, -r),
        c + vec2(k, -k),
        c + vec2(r, 0.0),
        c + vec2(k, k),
        c + vec2(0.0, r),
        c + vec2(-k, k),
        c + vec2(-r, 0.0),
        c + vec2(-k, -k),
    ];
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}

fn setup_style(ctx: &egui::Context) {
    // Use the Mac's own interface font (system-ui).
    let mut fonts = egui::FontDefinitions::default();
    for path in ["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/SFCompact.ttf"] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("system".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                f.insert(0, "system".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = Color32::TRANSPARENT;
    style.visuals.window_fill = Color32::from_rgb(0x38, 0x34, 0x34);
    style.visuals.selection.bg_fill = PRIMARY;
    style.visuals.extreme_bg_color = Color32::from_rgb(0x2b, 0x28, 0x28);
    style.visuals.text_edit_bg_color = Some(Color32::from_rgb(0x2b, 0x28, 0x28));
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x40, 0x3d, 0x3d);
    style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x40, 0x3d, 0x3d);
    style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x4a, 0x46, 0x46);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x4a, 0x46, 0x46);
    style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x55, 0x51, 0x51);
    style.visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(10.0, 4.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(13.0));
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

fn heading(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t).strong().size(14.5).color(TEXT));
    ui.add_space(2.0);
}

fn ghost_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).size(12.5).color(TEXT))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(13))
        .min_size(vec2(0.0, 26.0))
}

fn ghost(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(ghost_button(label))
}

fn ghost_active(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(if active { Color32::WHITE } else { TEXT }))
            .fill(if active { muted_bg() } else { Color32::TRANSPARENT })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(13))
            .min_size(vec2(0.0, 26.0)),
    )
}

fn render_markdown(ui: &mut egui::Ui, text: &str, failed: bool) {
    if failed {
        ui.label(RichText::new(text).color(LIVE));
        return;
    }
    for line in text.lines() {
        let t = line.trim_end();
        if t.is_empty() {
            ui.add_space(4.0);
        } else if let Some(h) = t.strip_prefix("# ") {
            ui.label(RichText::new(h.replace("**", "")).strong().size(18.0).color(TEXT));
        } else if let Some(h) = t.strip_prefix("## ").or_else(|| t.strip_prefix("### ")) {
            ui.add_space(4.0);
            ui.label(RichText::new(h.replace("**", "")).strong().size(15.0).color(TEXT));
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("•").color(MUTED));
                ui.add(egui::Label::new(RichText::new(b.replace("**", "")).size(14.0).color(TEXT)).wrap());
            });
        } else if t.starts_with('_') && t.ends_with('_') && t.len() > 2 {
            ui.label(RichText::new(t.trim_matches('_')).size(12.5).color(MUTED));
        } else if t.starts_with("**") && t.ends_with("**") && t.len() > 4 {
            ui.label(RichText::new(t.trim_matches('*')).strong().color(TEXT));
        } else {
            ui.label(RichText::new(t.replace("**", "")).size(14.0).color(TEXT));
        }
    }
}
