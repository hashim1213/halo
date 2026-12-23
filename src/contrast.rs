//! Auto contrast: keeps Halo's text readable whatever is behind it.
//!
//! About once a second, a small picture of the screen behind the panel is
//! taken (with Halo's own windows left out). From its brightest parts
//! (the 90th percentile, since bright text or highlights behind Halo get in
//! the way as much as a bright page does) we work out how solid the panel
//! has to be for Halo's grey text to keep a 4.5:1 contrast (the usual
//! readability standard), and never make it less solid than the person's
//! own See-through setting.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// Halo's dimmest text (MUTED, #aaa6a6) and the panel colour (#292626),
/// as relative luminance.
const TEXT_LUM: f32 = 0.384;
const PANEL_LUM: f32 = 0.0198;
const TARGET_RATIO: f32 = 4.5;

/// How solid the panel must be (0..1) as measured, as f32 bits.
static NEEDED: AtomicU32 = AtomicU32::new(0);
/// Where the panel is on screen (points, global coordinates), or None while
/// it isn't showing; set by the app each frame.
static AREA: Mutex<Option<[f64; 4]>> = Mutex::new(None);

pub fn needed() -> f32 {
    f32::from_bits(NEEDED.load(Ordering::Relaxed))
}

pub fn set_area(area: Option<[f64; 4]>) {
    if let Ok(mut a) = AREA.lock() {
        *a = area;
    }
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Relative luminance of each pixel of RGBA data.
pub fn luminances(rgba: &[u8]) -> Vec<f32> {
    rgba.chunks_exact(4)
        .map(|p| 0.2126 * srgb_to_linear(p[0]) + 0.7152 * srgb_to_linear(p[1]) + 0.0722 * srgb_to_linear(p[2]))
        .collect()
}

/// How solid the panel must be over a background with these luminances.
pub fn needed_opacity(lums: &[f32]) -> f32 {
    if lums.is_empty() {
        return 0.0;
    }
    let mut v = lums.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let bright = v[((v.len() - 1) as f32 * 0.9) as usize];
    // Seen through the panel, the background is mixed with the panel colour:
    // a * panel + (1 - a) * background. Keep that dark enough for the text.
    let max_behind = (TEXT_LUM + 0.05) / TARGET_RATIO - 0.05;
    if bright <= max_behind {
        return 0.0;
    }
    ((bright - max_behind) / (bright - PANEL_LUM)).clamp(0.0, 1.0)
}

/// Start measuring the background behind the panel.
#[cfg(target_os = "macos")]
pub fn spawn(ctx: eframe::egui::Context) {
    std::thread::spawn(move || mac::run(ctx));
}

#[cfg(not(target_os = "macos"))]
pub fn spawn(_ctx: eframe::egui::Context) {}

/// Measure once (for `--check-contrast`): what's behind `area` and how solid
/// the panel would be.
#[cfg(target_os = "macos")]
pub fn measure_once(area: [f64; 4]) -> Result<(f32, f32), String> {
    let content = mac::content().ok_or("Screen Recording permission is needed")?;
    let lums = mac::sample(&content, area)?;
    let mut v = lums.clone();
    v.sort_by(|a, b| a.total_cmp(b));
    Ok((v[((v.len() - 1) as f32 * 0.9) as usize], needed_opacity(&lums)))
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use screencapturekit::prelude::*;
    use screencapturekit::screenshot_manager::{CGImageExt, SCScreenshotManager};
    use std::time::{Duration, Instant};

    /// What can be captured; can wait forever without permission, so it's
    /// asked on a side thread with a time limit.
    pub fn content() -> Option<SCShareableContent> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(SCShareableContent::get().ok());
        });
        rx.recv_timeout(Duration::from_secs(8)).ok().flatten()
    }

    /// A small picture of what's behind `area`, Halo left out, as luminances.
    pub fn sample(content: &SCShareableContent, area: [f64; 4]) -> Result<Vec<f32>, String> {
        let [x, y, w, h] = area;
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let displays = content.displays();
        let display = displays
            .iter()
            .find(|d| {
                let f = d.frame();
                cx >= f.origin.x && cx < f.origin.x + f.size.width && cy >= f.origin.y && cy < f.origin.y + f.size.height
            })
            .or(displays.first())
            .ok_or("no display")?;
        let f = display.frame();
        let me = std::process::id() as i32;
        let apps = content.applications();
        let mine: Vec<&SCRunningApplication> = apps.iter().filter(|a| a.process_id() == me).collect();
        let mut builder = SCContentFilter::create().with_display(display).with_excluding_windows(&[]);
        if !mine.is_empty() {
            builder = builder.with_excluding_applications(&mine, &[]);
        }
        let filter = builder.build().map_err(|e| format!("{e}"))?;
        // Clip to the display, relative to its corner.
        let rx = (x - f.origin.x).max(0.0);
        let ry = (y - f.origin.y).max(0.0);
        let rw = w.min(f.size.width - rx).max(1.0);
        let rh = h.min(f.size.height - ry).max(1.0);
        let config = SCStreamConfiguration::new()
            .with_source_rect(CGRect::new(rx, ry, rw, rh))
            .with_width(96)
            .with_height(((96.0 * rh / rw).round() as u32).clamp(8, 160))
            .with_shows_cursor(false);
        let img = SCScreenshotManager::capture_image(&filter, &config).map_err(|e| format!("{e}"))?;
        let rgba = img.rgba_data().map_err(|e| format!("{e}"))?;
        Ok(luminances(&rgba))
    }

    pub fn run(ctx: eframe::egui::Context) {
        let mut content: Option<SCShareableContent> = None;
        let mut fetched = Instant::now() - Duration::from_secs(3600);
        let mut failures = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(900));
            let area = AREA.lock().ok().and_then(|a| *a);
            let Some(area) = area else { continue };
            // Windows and displays change; look again now and then.
            if content.is_none() || fetched.elapsed() > Duration::from_secs(20) {
                content = super::mac::content();
                fetched = Instant::now();
                if content.is_none() {
                    // No permission yet: try again much later.
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
            }
            match sample(content.as_ref().unwrap(), area) {
                Ok(lums) => {
                    failures = 0;
                    let want = needed_opacity(&lums);
                    // Small changes aren't worth a visible shift.
                    if (want - needed()).abs() > 0.03 {
                        NEEDED.store(want.to_bits(), Ordering::Relaxed);
                        ctx.request_repaint();
                    }
                }
                Err(e) => {
                    failures += 1;
                    content = None;
                    if failures == 3 {
                        crate::dlog(format!("auto contrast can't see the screen: {e}"));
                    }
                    if failures >= 3 {
                        std::thread::sleep(Duration::from_secs(10));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_background_needs_nothing() {
        assert_eq!(needed_opacity(&vec![0.01; 100]), 0.0);
    }

    #[test]
    fn white_background_needs_a_solid_panel() {
        let a = needed_opacity(&vec![1.0; 100]);
        assert!(a > 0.9 && a <= 1.0, "{a}");
    }

    #[test]
    fn bright_text_on_dark_counts() {
        // A dark editor with 15% bright text behind the panel.
        let mut v = vec![0.01; 85];
        v.extend(vec![0.8; 15]);
        assert!(needed_opacity(&v) > 0.9);
        // A few stray bright pixels (under 10%) don't.
        let mut w = vec![0.01; 95];
        w.extend(vec![0.8; 5]);
        assert_eq!(needed_opacity(&w), 0.0);
    }

    #[test]
    fn result_meets_the_contrast_target() {
        for bg in [0.06f32, 0.1, 0.2, 0.5, 1.0] {
            let a = needed_opacity(&vec![bg; 10]);
            let seen = a * PANEL_LUM + (1.0 - a) * bg;
            let ratio = (TEXT_LUM + 0.05) / (seen + 0.05);
            assert!((ratio - TARGET_RATIO).abs() < 0.01, "bg {bg}: {ratio}");
        }
    }

    #[test]
    fn luminance_of_known_colours() {
        let l = luminances(&[255, 255, 255, 255, 0, 0, 0, 255, 0xaa, 0xa6, 0xa6, 255]);
        assert!((l[0] - 1.0).abs() < 1e-3);
        assert!(l[1].abs() < 1e-6);
        assert!((l[2] - TEXT_LUM).abs() < 0.01, "{}", l[2]);
    }
}
