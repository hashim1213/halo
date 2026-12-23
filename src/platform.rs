//! Small pieces that talk to the operating system: hiding the window from
//! screen sharing ("Undetectable") and system-wide keyboard shortcuts.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::mpsc::Sender;

/// Tell macOS whether other apps (screen sharing, recordings, screenshots)
/// may see this window. `ns_view` is the window's content view.
pub fn set_hidden_from_capture(ns_view: usize, hidden: bool) {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::AnyObject;
        if ns_view == 0 {
            return;
        }
        let view = ns_view as *mut AnyObject;
        let win: *mut AnyObject = objc2::msg_send![view, window];
        if !win.is_null() {
            // NSWindowSharingNone = 0, NSWindowSharingReadOnly = 1
            let kind: usize = if hidden { 0 } else { 1 };
            let _: () = objc2::msg_send![win, setSharingType: kind];
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (ns_view, hidden);
}

/// Turn window animations off: sets `[[view window] setAnimationBehavior: 2]` (NSWindowAnimationBehaviorNone)
/// and reports whether it took. Returns the same.
pub fn disable_window_animations(ns_view: usize) -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::AnyObject;
        if ns_view == 0 {
            return false;
        }
        let view = ns_view as *mut AnyObject;
        let win: *mut AnyObject = objc2::msg_send![view, window];
        if win.is_null() {
            return false;
        }
        const NONE: isize = 2;
        let _: () = objc2::msg_send![win, setAnimationBehavior: NONE];
        let now: isize = objc2::msg_send![win, animationBehavior];
        return now == NONE;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ns_view;
        false
    }
}

#[cfg(target_os = "macos")]
mod geom {
    use objc2::encode::{Encode, Encoding};
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Point {
        pub x: f64,
        pub y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Size {
        pub w: f64,
        pub h: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Rect {
        pub origin: Point,
        pub size: Size,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Insets {
        pub top: f64,
        pub left: f64,
        pub bottom: f64,
        pub right: f64,
    }
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }
    unsafe impl Encode for Insets {
        const ENCODING: Encoding =
            Encoding::Struct("NSEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
    }
}

/// The menu bar's height on the window's screen, in points, and whether the
/// screen has a camera notch in the middle of it.
pub fn menu_bar(ns_view: usize) -> Option<(f32, bool)> {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::{AnyClass, AnyObject};
        let mut screen: *mut AnyObject = std::ptr::null_mut();
        if ns_view != 0 {
            let win: *mut AnyObject = objc2::msg_send![ns_view as *mut AnyObject, window];
            if !win.is_null() {
                screen = objc2::msg_send![win, screen];
            }
        }
        if screen.is_null() {
            let cls = AnyClass::get(c"NSScreen")?;
            screen = objc2::msg_send![cls, mainScreen];
        }
        if screen.is_null() {
            return None;
        }
        let frame: geom::Rect = objc2::msg_send![screen, frame];
        let visible: geom::Rect = objc2::msg_send![screen, visibleFrame];
        let top_gap = (frame.origin.y + frame.size.h) - (visible.origin.y + visible.size.h);
        let responds: bool = objc2::msg_send![screen, respondsToSelector: objc2::sel!(safeAreaInsets)];
        let notch = responds && {
            let insets: geom::Insets = objc2::msg_send![screen, safeAreaInsets];
            insets.top > 0.0
        };
        // The menu bar may be set to hide itself; macOS's usual height then.
        let h = if top_gap > 1.0 { top_gap } else { 24.0 };
        return Some((h as f32, notch));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ns_view;
        None
    }
}

/// Whether the left mouse button is held down right now (anywhere).
pub fn mouse_down() -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::AnyClass;
        let Some(cls) = AnyClass::get(c"NSEvent") else { return false };
        let buttons: usize = objc2::msg_send![cls, pressedMouseButtons];
        return buttons & 1 != 0;
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// Put the window above the menu bar (`above_menu_bar`) or back at the
/// usual floating level.
pub fn set_above_menu_bar(ns_view: usize, above_menu_bar: bool) {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::AnyObject;
        if ns_view == 0 {
            return;
        }
        let win: *mut AnyObject = objc2::msg_send![ns_view as *mut AnyObject, window];
        if !win.is_null() {
            // NSStatusWindowLevel = 25 (over the menu bar), NSFloatingWindowLevel = 3.
            let level: isize = if above_menu_bar { 25 } else { 3 };
            let _: () = objc2::msg_send![win, setLevel: level];
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (ns_view, above_menu_bar);
}

/// The top edge of the window's screen in egui's coordinates (points, from
/// the main screen's top-left): (left, top, width).
pub fn screen_top(ns_view: usize) -> Option<(f32, f32, f32)> {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::{AnyClass, AnyObject};
        let cls = AnyClass::get(c"NSScreen")?;
        let screens: *mut AnyObject = objc2::msg_send![cls, screens];
        if screens.is_null() {
            return None;
        }
        let count: usize = objc2::msg_send![screens, count];
        if count == 0 {
            return None;
        }
        let primary: *mut AnyObject = objc2::msg_send![screens, objectAtIndex: 0usize];
        let mut screen: *mut AnyObject = std::ptr::null_mut();
        if ns_view != 0 {
            let win: *mut AnyObject = objc2::msg_send![ns_view as *mut AnyObject, window];
            if !win.is_null() {
                screen = objc2::msg_send![win, screen];
            }
        }
        if screen.is_null() {
            screen = primary;
        }
        let p: geom::Rect = objc2::msg_send![primary, frame];
        let f: geom::Rect = objc2::msg_send![screen, frame];
        let top = p.size.h - (f.origin.y + f.size.h);
        return Some((f.origin.x as f32, top as f32, f.size.w as f32));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ns_view;
        None
    }
}

/// Make Halo's window titled `title` a pure decoration: clicks go through
/// it, it sits just under Halo's own window (above ordinary windows), shows
/// on every Space and in full screen, and is hidden from screen sharing when
/// `hidden`. False until the window exists.
pub fn style_overlay(title: &str, hidden: bool) -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::{AnyClass, AnyObject};
        let Some(cls) = AnyClass::get(c"NSApplication") else { return false };
        let app: *mut AnyObject = objc2::msg_send![cls, sharedApplication];
        if app.is_null() {
            return false;
        }
        let windows: *mut AnyObject = objc2::msg_send![app, windows];
        if windows.is_null() {
            return false;
        }
        let count: usize = objc2::msg_send![windows, count];
        for i in 0..count {
            let win: *mut AnyObject = objc2::msg_send![windows, objectAtIndex: i];
            let t: *mut AnyObject = objc2::msg_send![win, title];
            if t.is_null() {
                continue;
            }
            let utf8: *const std::ffi::c_char = objc2::msg_send![t, UTF8String];
            if utf8.is_null() || std::ffi::CStr::from_ptr(utf8).to_str() != Ok(title) {
                continue;
            }
            // Floating is 3 (Halo's window); 2 keeps the glow under it.
            let _: () = objc2::msg_send![win, setLevel: 2isize];
            let _: () = objc2::msg_send![win, setIgnoresMouseEvents: true];
            let _: () = objc2::msg_send![win, setHasShadow: false];
            // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary
            let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
            let _: () = objc2::msg_send![win, setCollectionBehavior: behavior];
            let kind: usize = if hidden { 0 } else { 1 };
            let _: () = objc2::msg_send![win, setSharingType: kind];
            return true;
        }
        false
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, hidden);
        true
    }
}

/// The content view of the window, as a plain number (0 when unknown).
pub fn view_of(frame: &eframe::Frame) -> usize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|h| h.as_raw()) {
        #[cfg(target_os = "macos")]
        Ok(RawWindowHandle::AppKit(h)) => h.ns_view.as_ptr() as usize,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    ToggleVisibility,
    Ask,
    Clear,
    OpenSettings,
    ToggleSession,
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    ScrollUp,
    ScrollDown,
    /// Listen for a spoken command now (Cmd+Shift+Space).
    VoiceCommand,
}

/// The default shortcuts (CommandOrControl = Cmd on a Mac).
const KEYS: [(Action, bool, Code); 12] = [
    (Action::ToggleVisibility, false, Code::Backslash),
    (Action::Ask, false, Code::Enter),
    (Action::Clear, false, Code::KeyR),
    (Action::OpenSettings, false, Code::Comma),
    (Action::ToggleSession, true, Code::Backslash),
    (Action::MoveUp, false, Code::ArrowUp),
    (Action::MoveDown, false, Code::ArrowDown),
    (Action::MoveLeft, false, Code::ArrowLeft),
    (Action::MoveRight, false, Code::ArrowRight),
    (Action::ScrollUp, true, Code::ArrowUp),
    (Action::ScrollDown, true, Code::ArrowDown),
    (Action::VoiceCommand, true, Code::Space),
];

pub fn label(a: Action) -> &'static str {
    match a {
        Action::ToggleVisibility => "Cmd \\",
        Action::Ask => "Cmd Enter",
        Action::Clear => "Cmd R",
        Action::OpenSettings => "Cmd ,",
        Action::ToggleSession => "Cmd Shift \\",
        Action::MoveUp => "Cmd Up",
        Action::MoveDown => "Cmd Down",
        Action::MoveLeft => "Cmd Left",
        Action::MoveRight => "Cmd Right",
        Action::ScrollUp => "Cmd Shift Up",
        Action::ScrollDown => "Cmd Shift Down",
        Action::VoiceCommand => "Cmd Shift Space",
    }
}

fn hotkey(shift: bool, code: Code) -> HotKey {
    let mut m = Modifiers::META;
    if shift {
        m |= Modifiers::SHIFT;
    }
    HotKey::new(Some(m), code)
}

/// System-wide shortcuts. Some are only active while the
/// panel is showing, so Cmd Enter, Cmd R and Cmd Shift arrows keep working in
/// other apps while the assistant is hidden.
pub struct Shortcuts {
    manager: GlobalHotKeyManager,
    active: [bool; KEYS.len()],
}

impl Shortcuts {
    pub fn start(tx: Sender<crate::Ev>, ctx: eframe::egui::Context) -> Option<Self> {
        let manager = GlobalHotKeyManager::new().ok()?;
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state != HotKeyState::Pressed {
                return;
            }
            if let Some((a, _, _)) = KEYS.iter().find(|(_, s, c)| hotkey(*s, *c).id() == e.id) {
                let _ = tx.send(crate::Ev::Shortcut(*a));
                ctx.request_repaint();
            }
        }));
        Some(Self { manager, active: [false; KEYS.len()] })
    }

    /// Register or release each shortcut for the current state.
    pub fn update(&mut self, panel_showing: bool, settings_open: bool) {
        for (i, (a, shift, code)) in KEYS.iter().enumerate() {
            let want = match a {
                Action::ToggleVisibility
                | Action::ToggleSession
                | Action::MoveUp
                | Action::MoveDown
                | Action::MoveLeft
                | Action::MoveRight
                | Action::VoiceCommand => true,
                Action::OpenSettings => panel_showing || settings_open,
                Action::Ask | Action::Clear | Action::ScrollUp | Action::ScrollDown => {
                    panel_showing && !settings_open
                }
            };
            if want != self.active[i] {
                let hk = hotkey(*shift, *code);
                // If another app already owns a shortcut, don't keep retrying.
                let _ = if want { self.manager.register(hk) } else { self.manager.unregister(hk) };
                self.active[i] = want;
            }
        }
    }
}
