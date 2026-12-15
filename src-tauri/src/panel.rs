//! Single-WebView2 dual-mode (`Dashboard` / `Flyout` / `Hidden`) window coordinator.
//!
//! All native window mutations (`show`, `hide`, `set_min_size`, `set_size`, `set_position`,
//! `set_resizable`, `set_skip_taskbar`, `set_always_on_top`) run strictly serialized under
//! `AppState::panel_lifecycle_lock` so rapid taskbar clicks, blur auto-hide, shortcuts,
//! settings saves, and update recovery can never race or corrupt Dashboard geometry.

use crate::state::{AppState, WindowMode};
use crate::win_native::monitor::{
    flyout_position_for_tray, flyout_position_near_anchor, monitor_dpi_for_point,
    monitor_work_area_for_point, ScreenRect,
};
use crate::{
    apply_dashboard_geometry, sample_main_window_geometry, sync_side_effects_and_emit,
    trigger_watcher_refresh,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State};

pub const DASHBOARD_DEFAULT_W: u32 = 540;
pub const DASHBOARD_DEFAULT_H: u32 = 560;
pub const DASHBOARD_MIN_W_U32: u32 = 500;
pub const DASHBOARD_MIN_H_U32: u32 = 500;
pub const DASHBOARD_MAX_W_U32: u32 = 3840;
pub const DASHBOARD_MAX_H_U32: u32 = 2160;
pub const DASHBOARD_MIN_W: f64 = DASHBOARD_MIN_W_U32 as f64;
pub const DASHBOARD_MIN_H: f64 = DASHBOARD_MIN_H_U32 as f64;

pub const FLYOUT_LOGICAL_W: f64 = 380.0;
pub const FLYOUT_MIN_H: f64 = 220.0;
pub const FLYOUT_MAX_H: f64 = 640.0;
const FLYOUT_OPEN_BLUR_GRACE: Duration = Duration::from_millis(200);
const FLYOUT_REOPEN_DEBOUNCE: Duration = Duration::from_millis(260);

fn clamp_flyout_height_for_work_area(desired_logical_h: f64, work_area: ScreenRect, dpi: u32) -> f64 {
    let scale = (dpi.max(72) as f64) / 96.0;
    let work_logical_h = (work_area.height as f64) / scale;
    let max_h = (work_logical_h - 24.0).clamp(240.0, FLYOUT_MAX_H);
    desired_logical_h.clamp(FLYOUT_MIN_H, max_h)
}

/// Computes non-client frame delta (`outer - inner`) safely for a borderless window.
/// Returns `(0, 0)` when the window is minimized (`IsIconic`), has a degenerate client rect,
/// or reports an abnormally large non-client delta (`> 32` physical px).
pub(crate) fn safe_borderless_frame_delta(
    outer_w: i32,
    outer_h: i32,
    client_w: i32,
    client_h: i32,
    is_iconic: bool,
) -> (i32, i32) {
    if is_iconic || client_w <= 0 || client_h <= 0 || outer_w < client_w || outer_h < client_h {
        return (0, 0);
    }
    let dw = outer_w - client_w;
    let dh = outer_h - client_h;
    if dw > 32 || dh > 32 {
        return (0, 0);
    }
    (dw, dh)
}

/// Positions and sizes the Flyout window on the target monitor and returns the
/// authoritative clamped logical height applied for that monitor's work area & DPI.
fn position_flyout_window(
    main_win: &tauri::WebviewWindow,
    anchor: Option<ScreenRect>,
    from_tray: bool,
    desired_logical_h: f64,
) -> f64 {
    let (pt_x, pt_y) = anchor
        .map(|a| (a.x + a.width / 2, a.y + a.height / 2))
        .unwrap_or((0, 0));
    let work_area = monitor_work_area_for_point(pt_x, pt_y);
    let dpi = monitor_dpi_for_point(pt_x, pt_y);
    let scale = (dpi.max(72) as f64) / 96.0;

    let clamped_h = clamp_flyout_height_for_work_area(desired_logical_h, work_area, dpi);
    // Use `.ceil()` so fractional DPI scaling (e.g. 125%/150%) never rounds physical height
    // 0.2-0.5px below CSS content height and causes a phantom scrollbar in WebView2.
    let target_inner_w = (FLYOUT_LOGICAL_W * scale).ceil().max(260.0) as i32;
    let target_inner_h = (clamped_h * scale).ceil().max(180.0) as i32;
    let gap_px = (8.0 * scale).round() as i32;

    let calc = move |w: i32, h: i32| -> (i32, i32) {
        if from_tray {
            flyout_position_for_tray(anchor, w, h, work_area, gap_px)
        } else {
            let eff_anchor = anchor.unwrap_or(ScreenRect {
                x: work_area.right() - 220,
                y: work_area.bottom(),
                width: 120,
                height: 36,
            });
            flyout_position_near_anchor(eff_anchor, w, h, work_area, gap_px)
        }
    };

    // On Windows, consolidate geometry inspection, no-op short-circuit, atomic SetWindowPos,
    // and mixed-DPI cross-monitor verification into ONE owning-UI-thread callback so there is
    // zero 1-frame vertical jolt, zero stale WM_DPICHANGED size overwrite, and minimal IPC overhead.
    #[cfg(windows)]
    let handled_atomically = {
        use std::sync::atomic::AtomicBool;
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, IsIconic, IsWindow, SetWindowPos, SWP_NOACTIVATE,
            SWP_NOOWNERZORDER, SWP_NOZORDER,
        };

        if let Ok(raw_hwnd) = main_win.hwnd() {
            let hwnd_raw = raw_hwnd.0 as isize;
            let cancelled = Arc::new(AtomicBool::new(false));
            let cancelled_ui = Arc::clone(&cancelled);
            let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);

            let scheduled = main_win.run_on_main_thread(move || {
                if cancelled_ui.load(Ordering::SeqCst) {
                    return;
                }
                let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
                let ok = unsafe {
                    if !IsWindow(hwnd).as_bool() {
                        false
                    } else {
                        let read_metrics = || -> Option<(RECT, i32, i32, bool)> {
                            let mut wr = RECT::default();
                            let mut cr = RECT::default();
                            GetWindowRect(hwnd, &mut wr).ok()?;
                            GetClientRect(hwnd, &mut cr).ok()?;
                            let iconic = IsIconic(hwnd).as_bool();
                            Some((wr, cr.right - cr.left, cr.bottom - cr.top, iconic))
                        };

                        let (cur_wr, cur_dw, cur_dh, cur_iconic) = match read_metrics() {
                            Some((wr, cw, ch, iconic)) => {
                                let (dw, dh) = safe_borderless_frame_delta(
                                    wr.right - wr.left,
                                    wr.bottom - wr.top,
                                    cw,
                                    ch,
                                    iconic,
                                );
                                (Some(wr), dw, dh, iconic)
                            }
                            None => (None, 0, 0, false),
                        };

                        let target_w = target_inner_w.saturating_add(cur_dw);
                        let target_h = target_inner_h.saturating_add(cur_dh);
                        let (x1, y1) = calc(target_w, target_h);

                        let skip_mutation = cur_iconic
                            || cur_wr.is_some_and(|wr| {
                                wr.left == x1
                                    && wr.top == y1
                                    && (wr.right - wr.left) == target_w
                                    && (wr.bottom - wr.top) == target_h
                            });

                        if skip_mutation {
                            true
                        } else {
                            let first_ok = SetWindowPos(
                                hwnd,
                                None,
                                x1,
                                y1,
                                target_w,
                                target_h,
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                            )
                            .is_ok();

                            if first_ok {
                                // After moving across mixed-DPI monitors, Windows/tao may have
                                // overridden size via WM_GETMINMAXINFO / WM_DPICHANGED. Re-measure
                                // on the target monitor and apply one corrective atomic pass if needed.
                                if let Some((wr2, cw2, ch2, iconic2)) = read_metrics() {
                                    let (dw2, dh2) = safe_borderless_frame_delta(
                                        wr2.right - wr2.left,
                                        wr2.bottom - wr2.top,
                                        cw2,
                                        ch2,
                                        iconic2,
                                    );
                                    let expected_w = target_inner_w.saturating_add(dw2);
                                    let expected_h = target_inner_h.saturating_add(dh2);
                                    let (x2, y2) = calc(expected_w, expected_h);
                                    let actual_w = wr2.right - wr2.left;
                                    let actual_h = wr2.bottom - wr2.top;
                                    if wr2.left != x2
                                        || wr2.top != y2
                                        || actual_w != expected_w
                                        || actual_h != expected_h
                                    {
                                        let _ = SetWindowPos(
                                            hwnd,
                                            None,
                                            x2,
                                            y2,
                                            expected_w,
                                            expected_h,
                                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                                        );
                                    }
                                }
                            }
                            first_ok
                        }
                    }
                };
                let _ = tx.send(ok);
            });

            if scheduled.is_ok() {
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(ok) => ok,
                    Err(_) => {
                        cancelled.store(true, Ordering::SeqCst);
                        false
                    }
                }
            } else {
                false
            }
        } else {
            false
        }
    };
    #[cfg(not(windows))]
    let handled_atomically = false;

    if !handled_atomically {
        let (x1, y1) = calc(target_inner_w, target_inner_h);
        let _ = main_win.set_position(PhysicalPosition::new(x1, y1));
        let _ = main_win.set_size(PhysicalSize::new(
            target_inner_w as u32,
            target_inner_h as u32,
        ));

        let (actual_w, actual_h) = main_win
            .outer_size()
            .map(|s| (s.width as i32, s.height as i32))
            .unwrap_or((target_inner_w, target_inner_h));
        let (x2, y2) = calc(actual_w, actual_h);
        if x2 != x1 || y2 != y1 {
            let _ = main_win.set_position(PhysicalPosition::new(x2, y2));
        }
    }

    clamped_h
}

fn save_dashboard_geometry_if_applied(app: &AppHandle, st: &AppState) {
    let should_sample = {
        let g = st.inner.lock().unwrap();
        g.applied_window_mode == WindowMode::Dashboard && g.config.is_some()
    };
    if !should_sample {
        return;
    }
    let Some(geo) = sample_main_window_geometry(app) else {
        return;
    };
    let mut g = st.inner.lock().unwrap();
    if g.applied_window_mode != WindowMode::Dashboard {
        return;
    }
    if let Some(ref mut cfg) = g.config {
        apply_dashboard_geometry(cfg, geo);
    }
}

fn schedule_panel_reconcile(app: &AppHandle) {
    let app_async = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app_async.state::<Arc<AppState>>();
        let _lifecycle = st.panel_lifecycle_lock.lock().await;

        loop {
            if st.exiting.load(Ordering::SeqCst) {
                return;
            }

            let (
                gen,
                target_mode,
                applied_mode,
                target_visible,
                anchor,
                from_tray,
                flyout_h,
                saved_geo,
                topmost,
            ) = {
                let g = st.inner.lock().unwrap();
                let geo = g.config.as_ref().map(|c| {
                    (
                        c.window.x,
                        c.window.y,
                        c.window.width,
                        c.window.height,
                    )
                });
                let tm = g.config.as_ref().map(|c| c.window.topmost).unwrap_or(true);
                (
                    st.panel_gen.load(Ordering::SeqCst),
                    g.window_mode,
                    g.applied_window_mode,
                    g.main_visible,
                    g.flyout_anchor,
                    g.flyout_from_tray,
                    g.flyout_logical_height,
                    geo,
                    tm,
                )
            };

            let Some(main_win) = app_async.get_webview_window("main") else {
                return;
            };

            if !target_visible {
                // Save Dashboard geometry BEFORE hiding if currently showing Dashboard
                if applied_mode == WindowMode::Dashboard {
                    save_dashboard_geometry_if_applied(&app_async, &st);
                }
                let _ = main_win.hide();
                sync_side_effects_and_emit(&app_async);
            } else if target_mode == WindowMode::Flyout {
                // Save Dashboard geometry BEFORE transitioning to Flyout
                if applied_mode == WindowMode::Dashboard {
                    save_dashboard_geometry_if_applied(&app_async, &st);
                    st.inner.lock().unwrap().applied_window_mode = WindowMode::Flyout;
                }

                // Clear 500x500 minimum size constraint BEFORE shrinking to Flyout
                let _ = main_win.set_min_size(Some(LogicalSize::new(300.0, 180.0)));
                let _ = main_win.set_resizable(false);
                let _ = main_win.set_skip_taskbar(true);
                let _ = main_win.set_always_on_top(true);
                let _ = main_win.unminimize();

                position_flyout_window(&main_win, anchor, from_tray, flyout_h);

                // Stamp `flyout_opened_at` BEFORE show/set_focus so any immediate blur bounce
                // from Windows 11 tray overflow dismissal is covered by the 200ms open grace.
                {
                    let mut g = st.inner.lock().unwrap();
                    if st.panel_gen.load(Ordering::SeqCst) == gen {
                        g.flyout_opened_at = Some(Instant::now());
                    }
                }
                sync_side_effects_and_emit(&app_async);
                let _ = main_win.show();
                let _ = main_win.set_focus();
                {
                    let mut g = st.inner.lock().unwrap();
                    if st.panel_gen.load(Ordering::SeqCst) == gen {
                        g.flyout_opened_at = Some(Instant::now());
                    }
                }
                trigger_watcher_refresh(&app_async);
            } else {
                // Target: Dashboard visible
                let _ = main_win.set_min_size(Some(LogicalSize::new(
                    DASHBOARD_MIN_W,
                    DASHBOARD_MIN_H,
                )));
                let _ = main_win.set_resizable(true);
                let _ = main_win.set_skip_taskbar(false);
                let _ = main_win.set_always_on_top(topmost);
                let _ = main_win.unminimize();

                if applied_mode != WindowMode::Dashboard {
                    let (w, h) = saved_geo
                        .and_then(|(_, _, sw, sh)| Some((sw?, sh?)))
                        .unwrap_or((DASHBOARD_DEFAULT_W, DASHBOARD_DEFAULT_H));
                    let target_size = LogicalSize::new(
                        (w.clamp(DASHBOARD_MIN_W_U32, DASHBOARD_MAX_W_U32)) as f64,
                        (h.clamp(DASHBOARD_MIN_H_U32, DASHBOARD_MAX_H_U32)) as f64,
                    );

                    // Move to target monitor BEFORE sizing so LogicalSize scales with target DPI
                    let mut positioned = false;
                    if let Some((Some(sx), Some(sy), _, _)) = saved_geo {
                        let mon = monitor_work_area_for_point(sx + 200, sy + 180);
                        if sx >= mon.x - 100
                            && sx <= mon.right() - 80
                            && sy >= mon.y - 40
                            && sy <= mon.bottom() - 80
                        {
                            let _ = main_win.set_position(PhysicalPosition::new(sx, sy));
                            let _ = main_win.set_size(target_size);
                            positioned = true;
                        }
                    }
                    if !positioned {
                        let _ = main_win.set_size(target_size);
                        let _ = main_win.center();
                    }
                }

                sync_side_effects_and_emit(&app_async);
                let _ = main_win.show();
                let _ = main_win.set_focus();
                {
                    let mut g = st.inner.lock().unwrap();
                    if st.panel_gen.load(Ordering::SeqCst) == gen {
                        g.applied_window_mode = WindowMode::Dashboard;
                    }
                }
                trigger_watcher_refresh(&app_async);
            }

            if st.panel_gen.load(Ordering::SeqCst) != gen {
                continue;
            }
            return;
        }
    });
}

pub(crate) fn do_show_dashboard(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        state.panel_gen.fetch_add(1, Ordering::SeqCst);
        g.window_mode = WindowMode::Dashboard;
        g.main_visible = true;
        g.flyout_blur_locked = false;
    }
    schedule_panel_reconcile(app);
}

pub(crate) fn do_hide_to_taskbar(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        state.panel_gen.fetch_add(1, Ordering::SeqCst);
        if g.window_mode == WindowMode::Flyout && g.main_visible {
            g.last_flyout_hidden_at = Some(Instant::now());
        }
        g.main_visible = false;
        g.flyout_blur_locked = false;
    }
    schedule_panel_reconcile(app);
}

fn handle_flyout_toggle_click(app: &AppHandle, anchor: Option<ScreenRect>, from_tray: bool) {
    let state = app.state::<Arc<AppState>>();
    let action = {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        // Uninitialized first-run always opens full Dashboard for setup wizard
        if g.config.is_none() {
            state.panel_gen.fetch_add(1, Ordering::SeqCst);
            g.window_mode = WindowMode::Dashboard;
            g.main_visible = true;
            g.flyout_blur_locked = false;
            g.flyout_from_tray = false;
            true
        } else if g.window_mode == WindowMode::Flyout && g.main_visible {
            // Clicking taskbar pill / orb / tray icon while Flyout is open dismisses it
            state.panel_gen.fetch_add(1, Ordering::SeqCst);
            g.main_visible = false;
            g.flyout_blur_locked = false;
            g.last_flyout_hidden_at = Some(Instant::now());
            true
        } else if g
            .last_flyout_hidden_at
            .is_some_and(|t| t.elapsed() < FLYOUT_REOPEN_DEBOUNCE)
        {
            // Swallow the immediate click that caused `Focused(false)` to dismiss Flyout
            false
        } else {
            state.panel_gen.fetch_add(1, Ordering::SeqCst);
            g.window_mode = WindowMode::Flyout;
            g.main_visible = true;
            g.flyout_anchor = anchor;
            g.flyout_from_tray = from_tray;
            g.flyout_blur_locked = false;
            true
        }
    };
    if action {
        schedule_panel_reconcile(app);
    }
}

pub(crate) fn handle_taskbar_left_click(app: &AppHandle, anchor: ScreenRect) {
    handle_flyout_toggle_click(app, Some(anchor), false);
}

pub(crate) fn handle_tray_left_click(app: &AppHandle, anchor: Option<ScreenRect>) {
    handle_flyout_toggle_click(app, anchor, true);
}

pub(crate) fn handle_main_focus_lost(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let should_hide = {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst)
            || g.window_mode != WindowMode::Flyout
            || !g.main_visible
            || g.busy
            || g.flyout_blur_locked
            || g.flyout_opened_at
                .is_some_and(|t| t.elapsed() < FLYOUT_OPEN_BLUR_GRACE)
        {
            false
        } else {
            state.panel_gen.fetch_add(1, Ordering::SeqCst);
            g.main_visible = false;
            g.flyout_blur_locked = false;
            g.last_flyout_hidden_at = Some(Instant::now());
            true
        }
    };
    if should_hide {
        schedule_panel_reconcile(app);
    }
}

pub(crate) fn toggle_panel_visibility(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let currently_visible = {
        let g = state.inner.lock().unwrap();
        g.main_visible
    };
    let is_minimized = app
        .get_webview_window("main")
        .and_then(|w| w.is_minimized().ok())
        .unwrap_or(false);
    if currently_visible && !is_minimized {
        do_hide_to_taskbar(app);
    } else {
        do_show_dashboard(app);
    }
}

pub(crate) fn sync_dashboard_topmost(app: &AppHandle, topmost: bool) {
    let app_async = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app_async.state::<Arc<AppState>>();
        let _lifecycle = st.panel_lifecycle_lock.lock().await;
        let is_dashboard = {
            let g = st.inner.lock().unwrap();
            !st.exiting.load(Ordering::SeqCst) && g.applied_window_mode == WindowMode::Dashboard
        };
        if is_dashboard {
            if let Some(main_win) = app_async.get_webview_window("main") {
                let _ = main_win.set_always_on_top(topmost);
            }
        }
    });
}

#[tauri::command]
pub async fn cmd_frontend_ready(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let st = Arc::clone(state.inner());
    let _lifecycle = st.panel_lifecycle_lock.lock().await;
    if st.exiting.load(Ordering::SeqCst) || st.panel_gen.load(Ordering::SeqCst) != 0 {
        return Ok(());
    }
    let topmost = {
        let mut g = st.inner.lock().unwrap();
        g.window_mode = WindowMode::Dashboard;
        g.applied_window_mode = WindowMode::Dashboard;
        g.main_visible = true;
        g.config.as_ref().map(|c| c.window.topmost).unwrap_or(true)
    };
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.set_always_on_top(topmost);
        let _ = main_win.show();
    }
    sync_side_effects_and_emit(&app);
    Ok(())
}

#[tauri::command]
pub async fn cmd_show_dashboard(app: AppHandle) {
    do_show_dashboard(&app);
}

#[tauri::command]
pub async fn cmd_hide_to_taskbar(app: AppHandle) {
    do_hide_to_taskbar(&app);
}

#[tauri::command]
pub async fn cmd_resize_flyout(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    logical_height: f64,
) -> Result<Option<f64>, String> {
    if !logical_height.is_finite() {
        return Ok(None);
    }
    let clamped_req = logical_height.clamp(FLYOUT_MIN_H, FLYOUT_MAX_H);
    let st = Arc::clone(state.inner());
    let _lifecycle = st.panel_lifecycle_lock.lock().await;

    let (anchor_opt, from_tray) = {
        let mut g = st.inner.lock().unwrap();
        if st.exiting.load(Ordering::SeqCst)
            || g.window_mode != WindowMode::Flyout
            || g.applied_window_mode != WindowMode::Flyout
            || !g.main_visible
        {
            return Ok(None);
        }
        g.flyout_logical_height = clamped_req;
        (g.flyout_anchor, g.flyout_from_tray)
    };

    if let Some(main_win) = app.get_webview_window("main") {
        let applied_h = position_flyout_window(&main_win, anchor_opt, from_tray, clamped_req);
        return Ok(Some(applied_h));
    }
    Ok(None)
}

#[tauri::command]
pub fn cmd_set_flyout_blur_lock(state: State<'_, Arc<AppState>>, locked: bool) {
    let mut g = state.inner.lock().unwrap();
    if g.window_mode == WindowMode::Flyout {
        g.flyout_blur_locked = locked;
    } else {
        g.flyout_blur_locked = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_borderless_frame_delta_guards_iconic_and_abnormal_sizes() {
        // Normal borderless window (0px or 2px DWM border)
        assert_eq!(safe_borderless_frame_delta(430, 380, 430, 380, false), (0, 0));
        assert_eq!(safe_borderless_frame_delta(432, 382, 430, 380, false), (2, 2));

        // Minimized / IsIconic window reports 160x28 outer and 0x0 client -> must not pollute size
        assert_eq!(safe_borderless_frame_delta(160, 28, 0, 0, true), (0, 0));
        assert_eq!(safe_borderless_frame_delta(160, 28, 0, 0, false), (0, 0));

        // Abnormal non-client delta (> 32px) falls back to (0, 0)
        assert_eq!(safe_borderless_frame_delta(500, 420, 430, 380, false), (0, 0));
        assert_eq!(safe_borderless_frame_delta(400, 360, 430, 380, false), (0, 0));
    }

    #[test]
    fn test_clamp_flyout_height_respects_small_high_dpi_work_area() {
        // 1080p at 200% DPI (192 DPI) -> logical work area height ~520px -> clamped to ~496px
        let wa = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let clamped = clamp_flyout_height_for_work_area(540.0, wa, 192);
        assert!((clamped - 496.0).abs() < 0.01);

        // Normal 1440p at 125% DPI -> 540px fits without clamping, and >640px clamps at FLYOUT_MAX_H
        let wa_big = ScreenRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1392,
        };
        assert!((clamp_flyout_height_for_work_area(540.0, wa_big, 120) - 540.0).abs() < 0.01);
        assert!(
            (clamp_flyout_height_for_work_area(720.0, wa_big, 120) - FLYOUT_MAX_H).abs() < 0.01
        );
    }
}
