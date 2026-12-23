//! Screen control for Halo's assistant: a small MCP server (JSON-RPC over
//! stdin/stdout) that Claude Code starts as `halo-assistant --computer-mcp`.
//! Being Halo's own program, it uses Halo's macOS permissions: Screen
//! Recording for screenshots and Accessibility for clicking and typing.
//!
//! Coordinates are in screenshot pixels: the screenshot is scaled down to at
//! most `SHOT_MAX_W` wide, and clicks are scaled back up to screen points.

use serde_json::{json, Value};
use std::io::{BufRead, Write};

const SHOT_MAX_W: f64 = 1400.0;

pub fn serve() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = msg.get("id").cloned() else { continue }; // a notification
        let method = msg["method"].as_str().unwrap_or_default();
        let reply = match method {
            "initialize" => json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "halo_computer", "version": env!("CARGO_PKG_VERSION")},
            }),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or_default();
                let args = msg["params"]["arguments"].clone();
                match call(name, &args) {
                    Ok(content) => json!({"content": content}),
                    Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
                }
            }
            "ping" => json!({}),
            _ => {
                let err = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown method"}});
                let _ = writeln!(out, "{err}");
                let _ = out.flush();
                continue;
            }
        };
        let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "result": reply}));
        let _ = out.flush();
    }
}

fn tools() -> Value {
    let xy = json!({
        "x": {"type": "number", "description": "x in screenshot pixels"},
        "y": {"type": "number", "description": "y in screenshot pixels"},
    });
    let with = |extra: Value| {
        let mut p = xy.clone();
        if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        p
    };
    json!([
        {
            "name": "screenshot",
            "description": "See the Mac's main screen. Take one before acting and after each step to check it worked. Coordinates for the other tools are pixels in this image.",
            "inputSchema": {"type": "object", "properties": {}},
        },
        {
            "name": "click",
            "description": "Click at a point (left button unless button is \"right\"; count 2 for a double-click).",
            "inputSchema": {"type": "object", "properties": with(json!({
                "button": {"type": "string", "enum": ["left", "right"]},
                "count": {"type": "integer", "minimum": 1, "maximum": 3},
            })), "required": ["x", "y"]},
        },
        {
            "name": "move",
            "description": "Move the pointer to a point (for hover menus).",
            "inputSchema": {"type": "object", "properties": xy, "required": ["x", "y"]},
        },
        {
            "name": "drag",
            "description": "Press at (x, y), drag to (to_x, to_y) and let go.",
            "inputSchema": {"type": "object", "properties": with(json!({
                "to_x": {"type": "number"}, "to_y": {"type": "number"},
            })), "required": ["x", "y", "to_x", "to_y"]},
        },
        {
            "name": "scroll",
            "description": "Scroll at a point. Positive dy scrolls down, negative up (lines).",
            "inputSchema": {"type": "object", "properties": with(json!({
                "dy": {"type": "integer"}, "dx": {"type": "integer"},
            })), "required": ["x", "y", "dy"]},
        },
        {
            "name": "type_text",
            "description": "Type text into whatever has keyboard focus.",
            "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
        },
        {
            "name": "key",
            "description": "Press a key or shortcut, e.g. \"return\", \"escape\", \"tab\", \"cmd+t\", \"cmd+shift+4\", \"down\", \"space\".",
            "inputSchema": {"type": "object", "properties": {"keys": {"type": "string"}}, "required": ["keys"]},
        },
        {
            "name": "open",
            "description": "Open an app by name (\"Safari\", \"Calendar\"), a file path, or a URL.",
            "inputSchema": {"type": "object", "properties": {"target": {"type": "string"}}, "required": ["target"]},
        },
        {
            "name": "wait",
            "description": "Wait for something to load (seconds, at most 10).",
            "inputSchema": {"type": "object", "properties": {"seconds": {"type": "number"}}, "required": ["seconds"]},
        },
    ])
}

fn num(args: &Value, k: &str) -> Result<f64, String> {
    args[k].as_f64().ok_or_else(|| format!("missing {k}"))
}

fn text(s: impl Into<String>) -> Vec<Value> {
    vec![json!({"type": "text", "text": s.into()})]
}

fn call(name: &str, args: &Value) -> Result<Vec<Value>, String> {
    crate::dlog(format!("computer: {name} {args}"));
    match name {
        "screenshot" => screenshot(),
        "open" => {
            let t = args["target"].as_str().ok_or("missing target")?;
            let looks_like_app = !t.contains('/') && !t.contains(':') && !t.contains('.');
            let mut cmd = std::process::Command::new("open");
            if looks_like_app {
                cmd.args(["-a", t]);
            } else {
                cmd.arg(t);
            }
            let out = cmd.output().map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(format!("couldn't open {t}: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
            std::thread::sleep(std::time::Duration::from_millis(800));
            Ok(text(format!("opened {t}")))
        }
        "wait" => {
            let s = num(args, "seconds")?.clamp(0.0, 10.0);
            std::thread::sleep(std::time::Duration::from_secs_f64(s));
            Ok(text("done"))
        }
        _ => {
            mac::check_trusted()?;
            let at = |kx: &str, ky: &str| -> Result<(f64, f64), String> {
                let s = mac::scale();
                Ok((num(args, kx)? * s, num(args, ky)? * s))
            };
            match name {
                "click" => {
                    let (x, y) = at("x", "y")?;
                    let right = args["button"].as_str() == Some("right");
                    let count = args["count"].as_i64().unwrap_or(1).clamp(1, 3);
                    mac::click(x, y, right, count);
                    Ok(text("clicked"))
                }
                "move" => {
                    let (x, y) = at("x", "y")?;
                    mac::move_to(x, y);
                    Ok(text("moved"))
                }
                "drag" => {
                    let (x, y) = at("x", "y")?;
                    let (tx, ty) = at("to_x", "to_y")?;
                    mac::drag(x, y, tx, ty);
                    Ok(text("dragged"))
                }
                "scroll" => {
                    let (x, y) = at("x", "y")?;
                    let dy = args["dy"].as_i64().unwrap_or(0) as i32;
                    let dx = args["dx"].as_i64().unwrap_or(0) as i32;
                    mac::scroll(x, y, dx, dy);
                    Ok(text("scrolled"))
                }
                "type_text" => {
                    let t = args["text"].as_str().ok_or("missing text")?;
                    mac::type_text(t);
                    Ok(text("typed"))
                }
                "key" => {
                    let k = args["keys"].as_str().ok_or("missing keys")?;
                    mac::key(k)?;
                    Ok(text(format!("pressed {k}")))
                }
                _ => Err(format!("unknown tool {name}")),
            }
        }
    }
}

fn screenshot() -> Result<Vec<Value>, String> {
    let dir = std::env::temp_dir().join(format!("halo-computer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("screen.jpg");
    let ok = std::process::Command::new("screencapture")
        .args(["-x", "-m", "-t", "jpg"])
        .arg(&path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok || !path.exists() {
        return Err("Couldn't take a screenshot: allow Halo in System Settings > Privacy & Security > Screen Recording".into());
    }
    let (w, h) = mac::screen_points();
    let img_w = w.min(SHOT_MAX_W).round();
    let img_h = (h * img_w / w).round();
    let _ = std::process::Command::new("sips")
        .args(["--resampleHeightWidth", &img_h.to_string(), &img_w.to_string(), "-s", "formatOptions", "70"])
        .arg(&path)
        .output();
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&path);
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(vec![
        json!({"type": "image", "data": data, "mimeType": "image/jpeg"}),
        json!({"type": "text", "text": format!("Screen: {img_w} x {img_h} pixels (use these coordinates).")}),
    ])
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        w: f64,
        h: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: CGPoint, button: u32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, w1: i32, w2: i32, w3: i32) -> *mut c_void;
        fn CGEventKeyboardSetUnicodeString(e: *mut c_void, len: usize, s: *const u16);
        fn CGEventSetFlags(e: *mut c_void, flags: u64);
        fn CGEventSetIntegerValueField(e: *mut c_void, field: u32, v: i64);
        fn CGEventPost(tap: u32, e: *mut c_void);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(p: *const c_void);
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    const HID: u32 = 0;
    const CLICK_STATE: u32 = 1;

    pub fn check_trusted() -> Result<(), String> {
        if unsafe { AXIsProcessTrusted() } {
            Ok(())
        } else {
            Err("Halo isn't allowed to control the Mac yet: turn Halo on in System Settings > Privacy & Security > Accessibility, then try again.".into())
        }
    }

    pub fn screen_points() -> (f64, f64) {
        let r = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        (r.size.w.max(1.0), r.size.h.max(1.0))
    }

    /// Screen points per screenshot pixel.
    pub fn scale() -> f64 {
        let (w, _) = screen_points();
        w / w.min(super::SHOT_MAX_W).round()
    }

    fn post(e: *mut c_void) {
        if !e.is_null() {
            unsafe {
                CGEventPost(HID, e);
                CFRelease(e);
            }
        }
    }

    fn mouse(kind: u32, x: f64, y: f64, button: u32, clicks: i64) {
        unsafe {
            let e = CGEventCreateMouseEvent(std::ptr::null(), kind, CGPoint { x, y }, button);
            if !e.is_null() && clicks > 0 {
                CGEventSetIntegerValueField(e, CLICK_STATE, clicks);
            }
            post(e);
        }
    }

    fn pause(ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }

    pub fn move_to(x: f64, y: f64) {
        mouse(5, x, y, 0, 0);
        pause(60);
    }

    pub fn click(x: f64, y: f64, right: bool, count: i64) {
        let (down, up, button) = if right { (3, 4, 1) } else { (1, 2, 0) };
        move_to(x, y);
        for n in 1..=count {
            mouse(down, x, y, button, n);
            pause(30);
            mouse(up, x, y, button, n);
            pause(70);
        }
    }

    pub fn drag(x: f64, y: f64, tx: f64, ty: f64) {
        move_to(x, y);
        mouse(1, x, y, 0, 1);
        pause(80);
        for i in 1..=20 {
            let t = i as f64 / 20.0;
            mouse(6, x + (tx - x) * t, y + (ty - y) * t, 0, 0);
            pause(15);
        }
        mouse(2, tx, ty, 0, 1);
        pause(60);
    }

    pub fn scroll(x: f64, y: f64, dx: i32, dy: i32) {
        move_to(x, y);
        // Lines; macOS's wheel is positive for up.
        post(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), 1, 2, -dy, -dx, 0) });
        pause(80);
    }

    pub fn type_text(t: &str) {
        let units: Vec<u16> = t.encode_utf16().collect();
        for chunk in units.chunks(16) {
            for down in [true, false] {
                unsafe {
                    let e = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                    if !e.is_null() {
                        CGEventKeyboardSetUnicodeString(e, chunk.len(), chunk.as_ptr());
                    }
                    post(e);
                }
            }
            pause(20);
        }
    }

    fn code(k: &str) -> Option<u16> {
        Some(match k {
            "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6, "x" => 7,
            "c" => 8, "v" => 9, "b" => 11, "q" => 12, "w" => 13, "e" => 14, "r" => 15,
            "y" => 16, "t" => 17, "1" => 18, "2" => 19, "3" => 20, "4" => 21, "6" => 22,
            "5" => 23, "=" => 24, "9" => 25, "7" => 26, "-" => 27, "8" => 28, "0" => 29,
            "]" => 30, "o" => 31, "u" => 32, "[" => 33, "i" => 34, "p" => 35, "l" => 37,
            "j" => 38, "'" => 39, "k" => 40, ";" => 41, "\\" => 42, "," => 43, "/" => 44,
            "n" => 45, "m" => 46, "." => 47, "`" => 50,
            "return" | "enter" => 36, "tab" => 48, "space" => 49, "delete" | "backspace" => 51,
            "escape" | "esc" => 53, "forwarddelete" => 117, "home" => 115, "end" => 119,
            "pageup" => 116, "pagedown" => 121, "left" => 123, "right" => 124, "down" => 125,
            "up" => 126, "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96,
            "f6" => 97, "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103,
            "f12" => 111,
            _ => return None,
        })
    }

    pub fn key(combo: &str) -> Result<(), String> {
        let mut flags = 0u64;
        let mut main = None;
        for part in combo.to_lowercase().split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part {
                "cmd" | "command" | "super" | "meta" => flags |= 1 << 20,
                "shift" => flags |= 1 << 17,
                "ctrl" | "control" => flags |= 1 << 18,
                "alt" | "option" | "opt" => flags |= 1 << 19,
                "fn" => flags |= 1 << 23,
                k => main = Some(code(k).ok_or_else(|| format!("unknown key {k}"))?),
            }
        }
        let main = main.ok_or("no key given")?;
        for down in [true, false] {
            unsafe {
                let e = CGEventCreateKeyboardEvent(std::ptr::null(), main, down);
                if !e.is_null() {
                    CGEventSetFlags(e, flags);
                }
                post(e);
            }
            pause(30);
        }
        pause(80);
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    pub fn check_trusted() -> Result<(), String> {
        Err("Screen control is only available on macOS.".into())
    }
    pub fn screen_points() -> (f64, f64) {
        (1.0, 1.0)
    }
    pub fn scale() -> f64 {
        1.0
    }
    pub fn move_to(_: f64, _: f64) {}
    pub fn click(_: f64, _: f64, _: bool, _: i64) {}
    pub fn drag(_: f64, _: f64, _: f64, _: f64) {}
    pub fn scroll(_: f64, _: f64, _: i32, _: i32) {}
    pub fn type_text(_: &str) {}
    pub fn key(_: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Ask macOS to list Halo under Accessibility (shows the system prompt the
/// first time). True when it's already allowed.
pub fn request_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::{AnyClass, AnyObject};
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXIsProcessTrustedWithOptions(options: *const AnyObject) -> bool;
        }
        let (Some(dict), Some(num), Some(st)) =
            (AnyClass::get(c"NSDictionary"), AnyClass::get(c"NSNumber"), AnyClass::get(c"NSString"))
        else {
            return false;
        };
        let yes: *mut AnyObject = objc2::msg_send![num, numberWithBool: true];
        let key: *mut AnyObject = objc2::msg_send![st, stringWithUTF8String: c"AXTrustedCheckOptionPrompt".as_ptr()];
        let opts: *mut AnyObject = objc2::msg_send![dict, dictionaryWithObject: yes, forKey: key];
        return AXIsProcessTrustedWithOptions(opts);
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// Whether Halo may control the Mac (Accessibility).
pub fn trusted() -> bool {
    mac::check_trusted().is_ok()
}
