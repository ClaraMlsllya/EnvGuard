use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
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
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SetWindowPos, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN,
        SWP_NOACTIVATE, SWP_NOSIZE,
    };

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

    pub fn monitor_full_rect_for_point(x: i32, y: i32) -> ScreenRect {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let r = info.rcMonitor;
                return ScreenRect {
                    x: r.left,
                    y: r.top,
                    width: (r.right - r.left).max(1),
                    height: (r.bottom - r.top).max(1),
                };
            }
            monitor_work_area_for_point(x, y)
        }
    }

    pub fn get_cursor_pos() -> Option<(i32, i32)> {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                Some((pt.x, pt.y))
            } else {
                None
            }
        }
    }

    pub fn set_window_pos_topmost(hwnd_raw: isize, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(
                HWND(hwnd_raw as *mut core::ffi::c_void),
                HWND_TOPMOST,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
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

    pub fn monitor_full_rect_for_point(_x: i32, _y: i32) -> ScreenRect {
        ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }

    pub fn get_cursor_pos() -> Option<(i32, i32)> {
        None
    }

    pub fn set_window_pos_topmost(_hwnd_raw: isize, _x: i32, _y: i32) {}
}

pub use imp::{
    all_monitor_rects, get_cursor_pos, monitor_full_rect_for_point, monitor_work_area_for_point,
    set_window_pos_topmost,
};

pub fn detect_dock_edge_in_rect(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    mon: ScreenRect,
) -> Option<String> {
    // Windows enforces a minimum top-level window width (SM_CXMINTRACK, ~204-213px at 150% DPI),
    // so `win_w` can be wider than the visible sphere (~win_h). Use `.max(0)` so pushing the
    // visible sphere flush against or past an edge always snaps cleanly.
    let ball_size = win_h.min(win_w).max(60);
    let threshold = (ball_size / 2).max(40);
    // Visible sphere is centered in the window while dragging freely.
    let vis_left = x + (win_w - ball_size) / 2;
    let vis_right = vis_left + ball_size;
    let vis_top = y + (win_h - ball_size) / 2;
    let vis_bottom = vis_top + ball_size;

    let distances = [
        ("left", (vis_left - mon.x).max(0)),
        ("right", (mon.right() - vis_right).max(0)),
        ("top", (vis_top - mon.y).max(0)),
        ("bottom", (mon.bottom() - vis_bottom).max(0)),
    ];
    let (edge, dist) = distances.into_iter().min_by_key(|(_, d)| *d)?;
    if dist <= threshold {
        Some(edge.to_string())
    } else {
        None
    }
}

pub fn detect_dock_edge_for_cursor(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    cursor: Option<(i32, i32)>,
) -> (Option<String>, ScreenRect) {
    let (ref_x, ref_y) = cursor.unwrap_or((x + win_w / 2, y + win_h / 2));
    let mon = monitor_work_area_for_point(ref_x, ref_y);
    let edge = detect_dock_edge_in_rect(x, y, win_w, win_h, mon);
    (edge, mon)
}

pub fn dock_orb_position(
    edge: &str,
    anchor: i32,
    win_w: i32,
    win_h: i32,
    mon: ScreenRect,
    _peek: bool,
) -> (i32, i32) {
    // Keep the orb window strictly inside its host monitor so it NEVER bleeds
    // across dual-monitor bezels. Inside the viewport, CSS anchors the sphere
    // directly to the true viewport edge (e.g. `right: -27px`) so even when
    // Windows enforces SM_CXMINTRACK width, the sphere still docks flush as a half-circle.
    match edge {
        "left" => {
            let y = anchor.clamp(mon.y, (mon.bottom() - win_h).max(mon.y));
            (mon.x, y)
        }
        "right" => {
            let y = anchor.clamp(mon.y, (mon.bottom() - win_h).max(mon.y));
            ((mon.right() - win_w).max(mon.x), y)
        }
        "top" => {
            let x = anchor.clamp(mon.x, (mon.right() - win_w).max(mon.x));
            (x, mon.y)
        }
        "bottom" => {
            let x = anchor.clamp(mon.x, (mon.right() - win_w).max(mon.x));
            (x, (mon.bottom() - win_h).max(mon.y))
        }
        _ => (
            (mon.right() - win_w - 24).max(mon.x),
            (mon.bottom() - win_h - 80).max(mon.y),
        ),
    }
}

pub fn clamp_orb_to_monitor(x: i32, y: i32, win_w: i32, win_h: i32) -> (i32, i32) {
    let mon = monitor_work_area_for_point(x + win_w / 2, y + win_h / 2);
    (
        x.clamp(mon.x, (mon.right() - win_w).max(mon.x)),
        y.clamp(mon.y, (mon.bottom() - win_h).max(mon.y)),
    )
}

pub fn panel_position_near_orb(
    orb_x: i32,
    orb_y: i32,
    win_w: i32,
    win_h: i32,
    panel_w: i32,
    panel_h: i32,
) -> (i32, i32) {
    let cx = orb_x + win_w / 2;
    let cy = orb_y + win_h / 2;
    let mon = monitor_work_area_for_point(cx, cy);
    clamp_panel_in_rect(cx - panel_w / 2, cy - panel_h / 2, panel_w, panel_h, mon)
}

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

pub fn is_cursor_in_dock_hover(
    cursor: (i32, i32),
    edge: &str,
    anchor: i32,
    win_size: (i32, i32),
    mon: ScreenRect,
    peeked: bool,
) -> bool {
    let (px, py) = cursor;
    let (win_w, win_h) = win_size;
    // Use visible sphere size (bounded by `win_h.min(win_w)`) instead of SM_CXMINTRACK width
    // so hovering away from the popped-out sphere collapses it promptly.
    let ball_size = win_h.min(win_w).max(60);
    let half = ball_size / 2;
    let margin = 12;
    let (win_x, win_y) = dock_orb_position(edge, anchor, win_w, win_h, mon, peeked);
    let span = if peeked { ball_size + margin } else { half + margin };

    match edge {
        "left" => {
            px >= mon.x
                && px <= mon.x + span
                && py >= win_y - margin
                && py <= win_y + win_h + margin
        }
        "right" => {
            px >= mon.right() - span
                && px <= mon.right()
                && py >= win_y - margin
                && py <= win_y + win_h + margin
        }
        "top" => {
            let cx = win_x + win_w / 2;
            py >= mon.y
                && py <= mon.y + span
                && px >= cx - half - margin
                && px <= cx + half + margin
        }
        "bottom" => {
            let cx = win_x + win_w / 2;
            py >= mon.bottom() - span
                && py <= mon.bottom()
                && px >= cx - half - margin
                && px <= cx + half + margin
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dock_edge_snaps_even_with_sm_cxmintrack_width() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1400,
        };
        // 150% DPI: Windows forces win_w=213 while win_h=114
        // User pushes visible sphere to right edge (win_x = 2560 - 213 = 2347)
        assert_eq!(
            detect_dock_edge_in_rect(2347, 981, 213, 114, mon),
            Some("right".to_string())
        );
        // User pushes visible sphere flush to left edge (win_x = -50)
        assert_eq!(
            detect_dock_edge_in_rect(-50, 400, 213, 114, mon),
            Some("left".to_string())
        );
        // Center of screen floats freely
        assert_eq!(detect_dock_edge_in_rect(1000, 600, 213, 114, mon), None);
    }

    #[test]
    fn test_dock_position_never_bleeds_outside_host_monitor() {
        let right_mon = ScreenRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1400,
        };
        let (x, y) = dock_orb_position("left", 500, 213, 114, right_mon, false);
        assert_eq!(x, 1920);
        assert_eq!(y, 500);
        let (rx, _) = dock_orb_position("right", 500, 213, 114, right_mon, false);
        assert_eq!(rx, 1920 + 2560 - 213);
    }

    #[test]
    fn test_clamp_panel_in_rect_never_panics_when_panel_exceeds_monitor() {
        let small_mon = ScreenRect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        // Exact equal width/height previously panicked in `clamp(mon.x + 8, mon.x)`
        assert_eq!(clamp_panel_in_rect(120, 80, 800, 600, small_mon), (100, 50));
        // Larger than monitor also aligns cleanly to monitor origin
        assert_eq!(clamp_panel_in_rect(50, 10, 1200, 900, small_mon), (100, 50));
    }
}
