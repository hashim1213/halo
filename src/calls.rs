//! Noticing calls: another app (Zoom, Teams, a browser...) using the microphone.

use crate::Ev;
use std::sync::mpsc::Sender;
use std::time::Duration;

pub fn spawn_watcher(ev: Sender<Ev>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || loop {
        let (apps, busy) = check();
        if ev.send(Ev::Calls { apps, device_busy: busy }).is_err() {
            return;
        }
        ctx.request_repaint();
        std::thread::sleep(Duration::from_secs(2));
    });
}

#[cfg(target_os = "macos")]
fn check() -> (Option<Vec<String>>, bool) {
    let busy = mac::default_input_busy();
    let apps = mac::other_pids_using_mic().map(|pids| {
        let mut names: Vec<String> = pids
            .into_iter()
            .filter_map(process_name)
            .filter(|n| !ignored(n))
            .map(|n| friendly(&n))
            .collect();
        names.sort();
        names.dedup();
        names
    });
    (apps, busy)
}

#[cfg(not(target_os = "macos"))]
fn check() -> (Option<Vec<String>>, bool) {
    (None, false)
}

#[allow(dead_code)]
fn process_name(pid: i32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        return None;
    }
    // Prefer the .app name when the process lives inside a bundle.
    if let Some(i) = s.find(".app/") {
        let before = &s[..i];
        let name = before.rsplit('/').next().unwrap_or(before);
        return Some(name.to_string());
    }
    Some(s.rsplit('/').next().unwrap_or(&s).to_string())
}

#[allow(dead_code)]
fn ignored(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "coreaudiod",
        "siri",
        "corespeech",
        "speechrecognition",
        "localspeech",
        "assistantd",
        "dictation",
        "halo-assistant",
        // macOS's screen and audio recording service: it shows up as using
        // the mic whenever Halo itself captures call sound.
        "replayd",
        "controlcenter",
    ]
    .iter()
    .any(|k| n.contains(k))
        // Another copy of Halo itself (a test run, say) isn't a meeting.
        || n == "halo"
}

#[allow(dead_code)]
fn friendly(name: &str) -> String {
    let n = name.to_lowercase();
    let pairs = [
        ("zoom", "Zoom"),
        ("teams", "Microsoft Teams"),
        ("chrome", "Google Chrome"),
        ("safari", "Safari"),
        ("webkit", "Safari"),
        ("firefox", "Firefox"),
        ("arc", "Arc"),
        ("brave", "Brave"),
        ("edge", "Microsoft Edge"),
        ("slack", "Slack"),
        ("facetime", "FaceTime"),
        ("avconference", "FaceTime"),
        ("discord", "Discord"),
        ("webex", "Webex"),
        ("whatsapp", "WhatsApp"),
        ("skype", "Skype"),
    ];
    for (k, v) in pairs {
        if n.contains(k) {
            return v.to_string();
        }
    }
    name.to_string()
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    #[repr(C)]
    struct Addr {
        selector: u32,
        scope: u32,
        element: u32,
    }

    const SYSTEM_OBJECT: u32 = 1;
    const SCOPE_GLOBAL: u32 = 0x676c_6f62; // 'glob'
    const ELEMENT_MAIN: u32 = 0;
    const PROCESS_OBJECT_LIST: u32 = 0x7072_7323; // 'prs#'
    const PROCESS_PID: u32 = 0x7070_6964; // 'ppid'
    const PROCESS_RUNNING_INPUT: u32 = 0x7069_7269; // 'piri'
    const DEFAULT_INPUT_DEVICE: u32 = 0x6449_6e20; // 'dIn '
    const DEVICE_RUNNING_SOMEWHERE: u32 = 0x676f_6e65; // 'gone'

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyDataSize(
            object: u32,
            address: *const Addr,
            qualifier_size: u32,
            qualifier: *const c_void,
            out_size: *mut u32,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Addr,
            qualifier_size: u32,
            qualifier: *const c_void,
            io_size: *mut u32,
            out_data: *mut c_void,
        ) -> i32;
    }

    fn addr(selector: u32) -> Addr {
        Addr {
            selector,
            scope: SCOPE_GLOBAL,
            element: ELEMENT_MAIN,
        }
    }

    fn get_u32(object: u32, selector: u32) -> Option<u32> {
        let a = addr(selector);
        let mut v: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let st = unsafe {
            AudioObjectGetPropertyData(
                object,
                &a,
                0,
                std::ptr::null(),
                &mut size,
                &mut v as *mut u32 as *mut c_void,
            )
        };
        (st == 0).then_some(v)
    }

    /// Process ids, other than ours, currently recording from an input.
    /// None when this macOS doesn't report it (before 14.2).
    pub fn other_pids_using_mic() -> Option<Vec<i32>> {
        let a = addr(PROCESS_OBJECT_LIST);
        let mut size: u32 = 0;
        let st = unsafe {
            AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size)
        };
        if st != 0 {
            return None;
        }
        let count = size as usize / std::mem::size_of::<u32>();
        let mut ids = vec![0u32; count];
        let st = unsafe {
            AudioObjectGetPropertyData(
                SYSTEM_OBJECT,
                &a,
                0,
                std::ptr::null(),
                &mut size,
                ids.as_mut_ptr() as *mut c_void,
            )
        };
        if st != 0 {
            return None;
        }
        let me = std::process::id() as i32;
        let mut pids = Vec::new();
        for id in ids {
            if get_u32(id, PROCESS_RUNNING_INPUT).unwrap_or(0) == 0 {
                continue;
            }
            if let Some(pid) = get_u32(id, PROCESS_PID) {
                let pid = pid as i32;
                if pid != me && pid > 0 {
                    pids.push(pid);
                }
            }
        }
        Some(pids)
    }

    pub fn default_input_busy() -> bool {
        match get_u32(SYSTEM_OBJECT, DEFAULT_INPUT_DEVICE) {
            Some(dev) if dev != 0 => get_u32(dev, DEVICE_RUNNING_SOMEWHERE).unwrap_or(0) != 0,
            _ => false,
        }
    }
}
