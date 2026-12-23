//! Running as a real Mac app. macOS only lists (and lets the person allow)
//! apps for Microphone and Screen Recording; a bare program started from the
//! build folder just gets silence and never shows up in System Settings.

/// Test and preview runs stay as they are.
pub fn is_test_run() -> bool {
    std::env::vars().any(|(k, _)| k.starts_with("HALO_"))
}

#[cfg(target_os = "macos")]
const INFO_PLIST: &str = include_str!("../Info.plist");

/// When this copy isn't inside an .app, refresh `target/bundle.noindex/Halo.app`
/// with this program, open it, and return true (the caller exits). The
/// ".noindex" folder keeps this build copy out of Spotlight, so only the
/// installed Halo shows up there.
#[cfg(target_os = "macos")]
pub fn relaunch_as_app() -> bool {
    use std::path::Path;
    use std::process::Command;

    let Ok(exe) = std::env::current_exe() else { return false };
    if exe.to_string_lossy().contains(".app/Contents/MacOS/") {
        return false;
    }
    // exe is <app>/target/<profile>/halo-assistant
    let Some(root) = exe.parent().and_then(Path::parent).and_then(Path::parent) else {
        return false;
    };
    if !root.join("Cargo.toml").exists() {
        return false;
    }
    let bundle = root.join("target").join("bundle.noindex").join("Halo.app");
    let macos = bundle.join("Contents").join("MacOS");
    let target = macos.join("halo-assistant");
    let plist = bundle.join("Contents").join("Info.plist");

    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let same_plist = std::fs::read_to_string(&plist).map(|s| s == INFO_PLIST).unwrap_or(false);
    let fresh = match (modified(&exe), modified(&target)) {
        (Some(a), Some(b)) => b >= a,
        _ => false,
    };
    if !fresh || !same_plist {
        if std::fs::create_dir_all(&macos).is_err()
            || std::fs::create_dir_all(bundle.join("Contents").join("Resources")).is_err()
            || std::fs::write(&plist, INFO_PLIST).is_err()
        {
            return false;
        }
        // Copy beside it and rename, so a running Halo.app isn't disturbed.
        let tmp = macos.join(".halo-assistant.new");
        if std::fs::copy(&exe, &tmp).is_err() || std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        let signed = Command::new("/usr/bin/codesign")
            // Same name-based identity as make-app.sh, so permissions survive rebuilds.
            .args([
                "--force",
                "--deep",
                "--sign",
                "-",
                "--identifier",
                "com.halo.assistant",
                "-r=designated => identifier \"com.halo.assistant\"",
            ])
            .arg(&bundle)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !signed {
            return false;
        }
    }
    Command::new("/usr/bin/open")
        .arg(&bundle)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub fn relaunch_as_app() -> bool {
    false
}

/// Ask for Microphone and Screen Recording up front, so Halo appears in
/// System Settings straight away instead of only when a call starts.
#[cfg(target_os = "macos")]
pub fn ask_permissions() {
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {
        static AVMediaTypeAudio: &'static AnyObject;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    // Once per build: if macOS refuses Halo, its saved permission may belong
    // to an earlier build (the switch shows on, yet access is refused).
    // Clear Halo's own entry so macOS asks again properly.
    let build = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| format!("{}-{:?}", m.len(), m.modified().ok()))
        .unwrap_or_default();
    let marker = crate::store::app_dir().join("permissions-checked");
    let first_run_of_build = std::fs::read_to_string(&marker).map(|s| s != build).unwrap_or(true);
    let _ = std::fs::create_dir_all(crate::store::app_dir());
    let _ = std::fs::write(&marker, &build);
    let reset = |service: &str| {
        let _ = std::process::Command::new("/usr/bin/tccutil")
            .args(["reset", service, "com.halo.assistant"])
            .output();
    };

    unsafe {
        if let Some(cls) = AnyClass::get(c"AVCaptureDevice") {
            // 0 = not asked yet, 1 = restricted, 2 = denied, 3 = allowed
            let mut status: isize = objc2::msg_send![cls, authorizationStatusForMediaType: AVMediaTypeAudio];
            if status == 2 && first_run_of_build {
                reset("Microphone");
                status = objc2::msg_send![cls, authorizationStatusForMediaType: AVMediaTypeAudio];
            }
            if status == 0 {
                let done = block2::RcBlock::new(|_granted: Bool| {});
                let _: () = objc2::msg_send![
                    cls,
                    requestAccessForMediaType: AVMediaTypeAudio,
                    completionHandler: &*done
                ];
            }
        }
        if !CGPreflightScreenCaptureAccess() {
            if first_run_of_build {
                reset("ScreenCapture");
                reset("AudioCapture");
            }
            CGRequestScreenCaptureAccess();
        }
    }
}

/// Only one Halo at a time. Returns false when another copy is already open
/// (that copy is brought forward instead).
pub fn claim_single_instance() -> bool {
    use std::os::unix::io::AsRawFd;
    let dir = crate::store::app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("halo.lock"))
    else {
        return true;
    };
    let got = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if got {
        // Held until Halo exits.
        std::mem::forget(file);
    } else {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("/usr/bin/open")
            .args(["-b", "com.halo.assistant"])
            .status();
    }
    got
}

#[cfg(not(target_os = "macos"))]
pub fn ask_permissions() {}

/// macOS can keep a permission tied to an earlier Halo build: the switch in
/// System Settings shows on, yet this build is refused. Clear Halo's own
/// entries, ask again, and open the right settings page.
#[cfg(target_os = "macos")]
pub fn refresh_permissions(mic: bool, call: bool) {
    std::thread::spawn(move || {
        use std::process::Command;
        let id = "com.halo.assistant";
        let mut services = Vec::new();
        if call {
            services.extend(["ScreenCapture", "AudioCapture"]);
        }
        if mic {
            services.push("Microphone");
        }
        for s in &services {
            let _ = Command::new("/usr/bin/tccutil").args(["reset", s, id]).output();
        }
        ask_permissions();
        let page = if call { "Privacy_ScreenCapture" } else { "Privacy_Microphone" };
        let _ = Command::new("/usr/bin/open")
            .arg(format!("x-apple.systempreferences:com.apple.preference.security?{page}"))
            .output();
    });
}

#[cfg(not(target_os = "macos"))]
pub fn refresh_permissions(_mic: bool, _call: bool) {}
