use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::ScreenRect;
    use std::mem::size_of;
    use windows::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe extern "system" fn enum_cb(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<ScreenRect>);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmonitor, &mut info).as_bool() {
            let r = info.rcMonitor;
            list.push(ScreenRect {
                x: r.left,
                y: r.top,
                width: (r.right - r.left).max(1),
                height: (r.bottom - r.top).max(1),
            });
        }
        BOOL(1)
    }

    pub fn all_monitor_rects() -> Vec<ScreenRect> {
        let mut rects = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_cb),
                LPARAM(&mut rects as *mut Vec<ScreenRect> as isize),
            );
        }
        if rects.is_empty() {
            let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
            let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
            rects.push(ScreenRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            });
        }
        rects
    }

    pub fn monitor_work_area_for_point(x: i32, y: i32) -> ScreenRect {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let r = info.rcWork;
                return ScreenRect {
                    x: r.left,
                    y: r.top,
                    width: (r.right - r.left).max(1),
                    height: (r.bottom - r.top).max(1),
                };
            }
            let w = GetSystemMetrics(SM_CXSCREEN).max(800);
            let h = GetSystemMetrics(SM_CYSCREEN).max(600);
            ScreenRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            }
        }
    }

    pub fn monitor_dpi_for_point(x: i32, y: i32) -> u32 {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                && dpi_x >= 72
            {
                return dpi_x;
            }
            96
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::ScreenRect;

    pub fn all_monitor_rects() -> Vec<ScreenRect> {
        vec![ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }]
    }

    pub fn monitor_work_area_for_point(_x: i32, _y: i32) -> ScreenRect {
        ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        }
    }

    pub fn monitor_dpi_for_point(_x: i32, _y: i32) -> u32 {
        96
    }
}

pub use imp::{all_monitor_rects, monitor_dpi_for_point, monitor_work_area_for_point};

pub fn clamp_panel_in_rect(
    raw_x: i32,
    raw_y: i32,
    panel_w: i32,
    panel_h: i32,
    mon: ScreenRect,
) -> (i32, i32) {
    let min_x = mon.x + 8;
    let max_x = mon.right() - panel_w - 8;
    let x = if max_x >= min_x {
        raw_x.clamp(min_x, max_x)
    } else {
        mon.x
    };
    let min_y = mon.y + 8;
    let max_y = mon.bottom() - panel_h - 8;
    let y = if max_y >= min_y {
        raw_y.clamp(min_y, max_y)
    } else {
        mon.y
    };
    (x, y)
}

/// Position a taskbar flyout centered horizontally over `anchor`, opening above a bottom taskbar
/// or below a top taskbar, strictly clamped inside the host monitor's work area (`work_area`).
pub fn flyout_position_near_anchor(
    anchor: ScreenRect,
    flyout_w: i32,
    flyout_h: i32,
    work_area: ScreenRect,
    gap_px: i32,
) -> (i32, i32) {
    let anchor_cx = anchor.x + anchor.width / 2;
    let raw_x = anchor_cx - flyout_w / 2;

    // Determine whether the taskbar sits below or above the work area
    let anchor_cy = anchor.y + anchor.height / 2;
    let work_cy = work_area.y + work_area.height / 2;
    let raw_y = if anchor_cy >= work_cy {
        // Bottom taskbar: align flyout bottom edge neatly above work area / anchor top
        anchor.y.min(work_area.bottom()) - gap_px - flyout_h
    } else {
        // Top taskbar: align flyout top edge neatly below work area / anchor bottom
        anchor.bottom().max(work_area.y) + gap_px
    };

    clamp_panel_in_rect(raw_x, raw_y, flyout_w, flyout_h, work_area)
}

/// Position a Magpie-style tray flyout:
/// - If `anchor` sits directly on a bottom or top taskbar strip, align cleanly above/below it.
/// - If `anchor` comes from inside the Windows 11 overflow popup (`^`) or is unavailable,
///   snap cleanly to the bottom-right corner of the monitor work area.
pub fn flyout_position_for_tray(
    anchor: Option<ScreenRect>,
    flyout_w: i32,
    flyout_h: i32,
    work_area: ScreenRect,
    gap_px: i32,
) -> (i32, i32) {
    if let Some(a) = anchor {
        let on_bottom_taskbar = a.y >= work_area.bottom() - 12;
        let on_top_taskbar = a.bottom() <= work_area.y + 12;
        if on_bottom_taskbar || on_top_taskbar {
            return flyout_position_near_anchor(a, flyout_w, flyout_h, work_area, gap_px);
        }
    }
    let margin = gap_px.max(10);
    let raw_x = work_area.right() - flyout_w - margin;
    let raw_y = work_area.bottom() - flyout_h - margin;
    clamp_panel_in_rect(raw_x, raw_y, flyout_w, flyout_h, work_area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_panel_in_rect_never_panics_when_panel_exceeds_monitor() {
        let small_mon = ScreenRect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        assert_eq!(clamp_panel_in_rect(120, 80, 800, 600, small_mon), (100, 50));
        assert_eq!(clamp_panel_in_rect(50, 10, 1200, 900, small_mon), (100, 50));
    }

    #[test]
    fn test_flyout_position_above_bottom_taskbar_and_clamped_horizontally() {
        let work = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1032,
        };
        // Anchor near right side of bottom taskbar
        let anchor = ScreenRect {
            x: 1620,
            y: 1039,
            width: 120,
            height: 34,
        };
        let (x, y) = flyout_position_near_anchor(anchor, 328, 300, work, 8);
        // Bottom edge rests at work.bottom() - 8 = 1024 -> y = 724
        assert_eq!(y, 724);
        // Horizontally centered on anchor (1680 - 164 = 1516), strictly inside [8, 1584]
        assert_eq!(x, 1516);

        // Anchor very close to right edge clamps cleanly to right margin
        let edge_anchor = ScreenRect {
            x: 1820,
            y: 1039,
            width: 90,
            height: 34,
        };
        let (ex, ey) = flyout_position_near_anchor(edge_anchor, 328, 300, work, 8);
        assert_eq!(ex, 1920 - 328 - 8);
        assert_eq!(ey, 724);
    }

    #[test]
    fn test_flyout_position_below_top_taskbar() {
        let work = ScreenRect {
            x: 0,
            y: 48,
            width: 1920,
            height: 1032,
        };
        let top_anchor = ScreenRect {
            x: 1500,
            y: 7,
            width: 120,
            height: 34,
        };
        let (x, y) = flyout_position_near_anchor(top_anchor, 328, 300, work, 8);
        assert_eq!(x, 1500 + 60 - 164);
        assert_eq!(y, 48 + 8);
    }

    #[test]
    fn test_flyout_position_for_tray_overflow_snaps_bottom_right() {
        let work = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1032,
        };
        // Icon clicked inside Windows 11 overflow popup above the taskbar
        let overflow_anchor = ScreenRect {
            x: 1620,
            y: 880,
            width: 32,
            height: 32,
        };
        let (x, y) = flyout_position_for_tray(Some(overflow_anchor), 344, 320, work, 10);
        assert_eq!(x, 1920 - 344 - 10);
        assert_eq!(y, 1032 - 320 - 10);

        // Icon pinned directly on the taskbar aligns right above the icon
        let direct_anchor = ScreenRect {
            x: 1700,
            y: 1044,
            width: 24,
            height: 24,
        };
        let (dx, dy) = flyout_position_for_tray(Some(direct_anchor), 344, 320, work, 8);
        assert_eq!(dy, 1032 - 8 - 320);
        assert_eq!(dx, 1712 - 172);
    }
}
