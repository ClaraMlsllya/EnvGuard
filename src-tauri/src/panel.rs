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

pub const DASHBOARD_DEFAULT_W: u32 = 520;
pub const DASHBOARD_DEFAULT_H: u32 = 540;
pub const DASHBOARD_MIN_W: f64 = 480.0;
pub const DASHBOARD_MIN_H: f64 = 480.0;

pub const FLYOUT_LOGICAL_W: f64 = 344.0;
pub const FLYOUT_MIN_H: f64 = 220.0;
pub const FLYOUT_MAX_H: f64 = 540.0;
const FLYOUT_OPEN_BLUR_GRACE: Duration = Duration::from_millis(200);
const FLYOUT_REOPEN_DEBOUNCE: Duration = Duration::from_millis(260);

fn clamp_flyout_height_for_work_area(desired_logical_h: f64, work_area: ScreenRect, dpi: u32) -> f64 {
    let scale = (dpi.max(72) as f64) / 96.0;
    let work_logical_h = (work_area.height as f64) / scale;
    let max_h = (work_logical_h - 24.0).clamp(240.0, FLYOUT_MAX_H);
    desired_logical_h.clamp(FLYOUT_MIN_H, max_h)
}

fn position_flyout_window(
    main_win: &tauri::WebviewWindow,
    anchor: Option<ScreenRect>,
    from_tray: bool,
    desired_logical_h: f64,
) {
    let (pt_x, pt_y) = anchor
        .map(|a| (a.x + a.width / 2, a.y + a.height / 2))
        .unwrap_or((0, 0));
    let work_area = monitor_work_area_for_point(pt_x, pt_y);
    let dpi = monitor_dpi_for_point(pt_x, pt_y);
    let scale = (dpi.max(72) as f64) / 96.0;

    let clamped_h = clamp_flyout_height_for_work_area(desired_logical_h, work_area, dpi);
    let target_w = (FLYOUT_LOGICAL_W * scale).round().max(260.0) as u32;
    let target_h = (clamped_h * scale).round().max(180.0) as u32;
    let gap_px = (8.0 * scale).round() as i32;

    let calc = |w: i32, h: i32| -> (i32, i32) {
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

    let (x1, y1) = calc(target_w as i32, target_h as i32);
    // Move to target monitor first, then enforce exact target PhysicalSize, then re-anchor
    // using measured `outer_size()` in case cross-monitor DPI change resized the frame.
    let _ = main_win.set_position(PhysicalPosition::new(x1, y1));
    let _ = main_win.set_size(PhysicalSize::new(target_w, target_h));

    let (actual_w, actual_h) = main_win
        .outer_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or((target_w as i32, target_h as i32));
    let (x2, y2) = calc(actual_w, actual_h);
    if x2 != x1 || y2 != y1 {
        let _ = main_win.set_position(PhysicalPosition::new(x2, y2));
    }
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

                // Clear 480x480 minimum size constraint BEFORE shrinking to Flyout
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
                        (w.clamp(480, 3840)) as f64,
                        (h.clamp(480, 2160)) as f64,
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
) -> Result<(), String> {
    if !logical_height.is_finite() {
        return Ok(());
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
            return Ok(());
        }
        g.flyout_logical_height = clamped_req;
        (g.flyout_anchor, g.flyout_from_tray)
    };

    if let Some(main_win) = app.get_webview_window("main") {
        position_flyout_window(&main_win, anchor_opt, from_tray, clamped_req);
    }
    Ok(())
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
