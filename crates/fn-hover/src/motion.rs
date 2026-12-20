//! Native Peek Card motion tokens shared by macOS (`NSAnimationContext` on `NSPanel`)
//! and Windows (`WS_EX_LAYERED` alpha fade on a tool window).
//!
//! Zero heavy animation libraries; GPU-only opacity/origin transitions that stay
//! inside the <40 MB always-on footprint and <50 ms reveal budget.

#[derive(Debug, Clone, Copy)]
pub struct PeekMotionSpec {
    pub dwell_ms: u64,
    pub enter_ms: u64,
    pub exit_ms: u64,
    pub hop_glide_ms: u64,
    pub offset_y_px: i32,
    pub reduced_motion: bool,
}

impl Default for PeekMotionSpec {
    fn default() -> Self {
        Self {
            dwell_ms: 600,
            enter_ms: 140,
            exit_ms: 90,
            hop_glide_ms: 120,
            offset_y_px: 6,
            reduced_motion: false,
        }
    }
}

impl PeekMotionSpec {
    pub fn effective_enter_ms(self) -> u64 {
        if self.reduced_motion {
            60
        } else {
            self.enter_ms
        }
    }

    pub fn effective_exit_ms(self) -> u64 {
        if self.reduced_motion { 0 } else { self.exit_ms }
    }

    pub fn effective_offset_y_px(self) -> i32 {
        if self.reduced_motion {
            0
        } else {
            self.offset_y_px
        }
    }
}
