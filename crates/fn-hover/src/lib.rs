//! Hover dwell detector and native Peek Card rendering contract.
//!
//! Coordinates use a **top-left global screen origin**:
//! - macOS: read directly from `CGEvent` (`CGEventGetLocation` / `event.cgEvent.location`),
//!   avoiding any Y-axis flip across displays.
//! - Windows: `GetCursorPos` already uses top-left virtual-screen coordinates.

pub mod motion;
// These modules are low-level Objective-C / Win32 FFI shims. They intentionally
// keep `unsafe fn` entry points to mirror the platform APIs they wrap; the
// safety contracts are documented per function. The legacy bodies rely on the
// pre-2024 implicit-unsafe behaviour, so the lint is silenced for the FFI glue
// only rather than for the whole crate.
#[cfg(target_os = "macos")]
#[allow(unsafe_op_in_unsafe_fn)]
pub mod macos;
#[cfg(target_os = "windows")]
#[allow(unsafe_op_in_unsafe_fn)]
pub mod windows;

use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DwellEvent {
    None,
    Triggered(ScreenPoint),
    Cancelled,
}

pub struct DwellTracker {
    radius_px: i32,
    delay: Duration,
    anchor: Option<(ScreenPoint, Instant)>,
    fired: bool,
}

impl Default for DwellTracker {
    fn default() -> Self {
        Self::new(4, Duration::from_millis(600))
    }
}

impl DwellTracker {
    pub fn new(radius_px: i32, delay: Duration) -> Self {
        Self {
            radius_px,
            delay,
            anchor: None,
            fired: false,
        }
    }

    pub fn update(&mut self, point: ScreenPoint, now: Instant) -> DwellEvent {
        match self.anchor {
            None => {
                self.anchor = Some((point, now));
                self.fired = false;
                DwellEvent::None
            }
            Some((anchor, started_at)) => {
                let dx = (point.x - anchor.x).abs();
                let dy = (point.y - anchor.y).abs();
                if dx > self.radius_px || dy > self.radius_px {
                    let was_fired = self.fired;
                    self.anchor = Some((point, now));
                    self.fired = false;
                    return if was_fired {
                        DwellEvent::Cancelled
                    } else {
                        DwellEvent::None
                    };
                }
                if !self.fired && now.duration_since(started_at) >= self.delay {
                    self.fired = true;
                    return DwellEvent::Triggered(point);
                }
                DwellEvent::None
            }
        }
    }

    pub fn cancel(&mut self) -> DwellEvent {
        let was_fired = self.fired;
        self.anchor = None;
        self.fired = false;
        if was_fired {
            DwellEvent::Cancelled
        } else {
            DwellEvent::None
        }
    }

    pub fn set_delay(&mut self, delay: Duration) {
        self.delay = delay;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFolder {
    pub path: PathBuf,
    pub view_hint: String,
    pub used_fallback: bool,
}

pub trait HoverResolver {
    fn is_file_manager_frontmost(&self) -> bool;
    fn resolve_folder_at(&self, point: ScreenPoint) -> Option<ResolvedFolder>;
}

/// Platform-native Peek Card renderer (no kept-alive webview; always-on budget < 40 MB).
/// - macOS: non-activating floating `NSPanel`
/// - Windows: `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` window
#[derive(Debug, Clone)]
pub struct PeekCardPayload {
    pub title: String,
    pub summary: String,
    pub body_preview: Option<String>,
    pub folder_path: Option<String>,
    pub tags: Vec<String>,
    pub status: Option<String>,
    pub accent_color: Option<String>,
    pub task_progress: Option<String>,
    pub stats_line: Option<String>,
    pub family_label: Option<String>,
    pub family_lines: Vec<String>,
    pub extra_sections: Vec<(String, String)>,
    pub image_path: Option<String>,
    pub is_code: bool,
    pub header_prefix: Option<String>,
}

pub trait NativePeekRenderer {
    fn show(&self, payload: &PeekCardPayload, anchor: ScreenPoint);
    fn hide(&self);
}
