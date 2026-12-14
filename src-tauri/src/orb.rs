use crate::config::save_config;
use crate::evaluator::EnvLevel;
use crate::state::{AppState, OrbDockPayload};
use crate::tray::build_orb_context_menu;
use crate::win_native::monitor::{
    clamp_orb_to_monitor, detect_dock_edge_for_cursor, dock_orb_position, get_cursor_pos,
    is_cursor_in_dock_hover, monitor_work_area_for_point, panel_position_near_orb,
    set_window_pos_topmost,
};
use crate::{emit_toast, sync_side_effects_and_emit, trigger_watcher_refresh};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

const ORB_LOGICAL_SIZE: f64 = 76.0;

fn create_orb_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, "orb", WebviewUrl::App("orb.html".into()))
        .title("EnvGuard Orb")
        .inner_size(ORB_LOGICAL_SIZE, ORB_LOGICAL_SIZE)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .visible(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .build()
}

pub(crate) fn orb_physical_size(app: &AppHandle) -> (i32, i32) {
    if let Some(orb_win) = app.get_webview_window("orb") {
        if let Ok(size) = orb_win.outer_size() {
            if size.width > 10 && size.height > 10 {
                return (size.width as i32, size.height as i32);
            }
        }
        if let Ok(scale) = orb_win.scale_factor() {
            let s = (ORB_LOGICAL_SIZE * scale).round() as i32;
            return (s, s);
        }
    }
    if let Some(main_win) = app.get_webview_window("main") {
        if let Ok(scale) = main_win.scale_factor() {
            let s = (ORB_LOGICAL_SIZE * scale).round() as i32;
            return (s, s);
        }
    }
    let s = ORB_LOGICAL_SIZE as i32;
    (s, s)
}

pub(crate) fn set_orb_physical_position(app: &AppHandle, x: i32, y: i32) {
    if let Some(orb_win) = app.get_webview_window("orb") {
        #[cfg(target_os = "windows")]
        {
            if let Ok(hwnd) = orb_win.hwnd() {
                set_window_pos_topmost(hwnd.0 as isize, x, y);
                return;
            }
        }
        let _ = orb_win.set_position(PhysicalPosition::new(x, y));
    }
}

pub(crate) fn compute_orb_display_pos(app: &AppHandle, state: &AppState, peek: bool) -> (i32, i32) {
    let (win_w, win_h) = orb_physical_size(app);
    let g = state.inner.lock().unwrap();
    if let Some(ref edge) = g.orb.dock_edge {
        let ref_pt = g.orb.pos.unwrap_or((100, 100));
        let mon = monitor_work_area_for_point(ref_pt.0 + win_w / 2, ref_pt.1 + win_h / 2);
        let anchor = g.orb.dock_anchor.unwrap_or_else(|| {
            if edge == "left" || edge == "right" {
                mon.y + (mon.height - win_h) / 2
            } else {
                mon.x + (mon.width - win_w) / 2
            }
        });
        return dock_orb_position(edge, anchor, win_w, win_h, mon, peek);
    }
    if let Some((x, y)) = g.orb.pos {
        return clamp_orb_to_monitor(x, y, win_w, win_h);
    }
    let mon = monitor_work_area_for_point(0, 0);
    (
        (mon.right() - win_w - 24).max(mon.x),
        (mon.bottom() - win_h - 80).max(mon.y),
    )
}

/// Recompute the orb's valid on-screen physical coordinates using its current real `outer_size`
/// (post-`SM_CXMINTRACK`) and enforce `HWND_TOPMOST` + visibility if it was hidden or drifted.
fn ensure_orb_visible_and_positioned(app: &AppHandle, state: &AppState, peek: bool) {
    let Some(orb_win) = app.get_webview_window("orb") else {
        return;
    };
    if orb_win.is_minimized().unwrap_or(false) {
        let _ = orb_win.unminimize();
    }
    if !orb_win.is_visible().unwrap_or(true) {
        let _ = orb_win.set_always_on_top(true);
        let _ = orb_win.show();
    }
    let (ox, oy) = compute_orb_display_pos(app, state, peek);
    {
        let mut g = state.inner.lock().unwrap();
        g.orb.pos = Some((ox, oy));
    }
    set_orb_physical_position(app, ox, oy);
}

fn schedule_orb_reconcile(app: &AppHandle) {
    let app_async = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app_async.state::<Arc<AppState>>();
        let _lifecycle = st.orb_lifecycle_lock.lock().await;

        loop {
            if st.exiting.load(Ordering::SeqCst) {
                return;
            }

            let (gen, collapsed, main_visible, orb_pos, topmost, dock_edge) = {
                let g = st.inner.lock().unwrap();
                (
                    st.orb_gen.load(Ordering::SeqCst),
                    g.collapsed,
                    g.main_visible,
                    g.orb.pos,
                    g.config.as_ref().map(|c| c.window.topmost).unwrap_or(true),
                    g.orb.dock_edge.clone(),
                )
            };

            if collapsed {
                if let Some(main_win) = app_async.get_webview_window("main") {
                    let _ = main_win.hide();
                }
                sync_side_effects_and_emit(&app_async);

                let orb_win = if let Some(existing) = app_async.get_webview_window("orb") {
                    existing
                } else {
                    let app_build = app_async.clone();
                    match tokio::task::spawn_blocking(move || create_orb_window(&app_build)).await {
                        Ok(Ok(win)) => win,
                        _ => {
                            let reverted = {
                                let mut g = st.inner.lock().unwrap();
                                if !st.exiting.load(Ordering::SeqCst)
                                    && st.orb_gen.load(Ordering::SeqCst) == gen
                                {
                                    st.orb_gen.fetch_add(1, Ordering::SeqCst);
                                    g.collapsed = false;
                                    g.main_visible = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            if reverted {
                                emit_toast(
                                    &app_async,
                                    "创建悬浮球窗口失败，已恢复主面板",
                                    "warning",
                                );
                            }
                            continue;
                        }
                    }
                };

                if st.exiting.load(Ordering::SeqCst) || st.orb_gen.load(Ordering::SeqCst) != gen {
                    continue;
                }

                let (pre_x, pre_y) = compute_orb_display_pos(&app_async, &st, false);
                let _ = orb_win.set_always_on_top(true);
                let _ = orb_win.set_position(PhysicalPosition::new(pre_x, pre_y));
                let _ = orb_win.unminimize();
                if orb_win.show().is_err() {
                    let _ = tokio::task::spawn_blocking(move || orb_win.destroy()).await;
                    let reverted = {
                        let mut g = st.inner.lock().unwrap();
                        if !st.exiting.load(Ordering::SeqCst)
                            && st.orb_gen.load(Ordering::SeqCst) == gen
                        {
                            st.orb_gen.fetch_add(1, Ordering::SeqCst);
                            g.collapsed = false;
                            g.main_visible = true;
                            true
                        } else {
                            false
                        }
                    };
                    if reverted {
                        emit_toast(&app_async, "显示悬浮球窗口失败，已恢复主面板", "warning");
                    }
                    continue;
                }

                ensure_orb_visible_and_positioned(&app_async, &st, false);
                st.wake_orb_hover();
                let _ = app_async.emit(
                    "orb-dock-changed",
                    OrbDockPayload {
                        dock_edge,
                        peeked: false,
                    },
                );
                sync_side_effects_and_emit(&app_async);

                if st.orb_gen.load(Ordering::SeqCst) != gen {
                    continue;
                }

                // One-shot async post-show realignment serialized under `orb_lifecycle_lock`.
                let app_realign = app_async.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let st2 = app_realign.state::<Arc<AppState>>();
                    let _guard = st2.orb_lifecycle_lock.lock().await;
                    let peek = {
                        let g = st2.inner.lock().unwrap();
                        if st2.exiting.load(Ordering::SeqCst)
                            || st2.orb_gen.load(Ordering::SeqCst) != gen
                            || !g.collapsed
                            || g.orb.dragging
                        {
                            return;
                        }
                        g.orb.peeked
                    };
                    ensure_orb_visible_and_positioned(&app_realign, &st2, peek);
                });
                return;
            } else {
                let (win_w, win_h) = orb_physical_size(&app_async);
                if let Some(orb_win) = app_async.get_webview_window("orb") {
                    let _ = orb_win.hide();
                }

                if main_visible {
                    if let Some(main_win) = app_async.get_webview_window("main") {
                        if let Some((ox, oy)) = orb_pos {
                            if let Ok(size) = main_win.outer_size() {
                                let (px, py) = panel_position_near_orb(
                                    ox,
                                    oy,
                                    win_w,
                                    win_h,
                                    size.width as i32,
                                    size.height as i32,
                                );
                                let _ = main_win.set_position(PhysicalPosition::new(px, py));
                            }
                        }
                        let _ = main_win.set_always_on_top(topmost);
                        let _ = main_win.unminimize();
                        let _ = main_win.show();
                        let _ = main_win.set_focus();
                    }
                    sync_side_effects_and_emit(&app_async);
                    trigger_watcher_refresh(&app_async);
                } else {
                    if let Some(main_win) = app_async.get_webview_window("main") {
                        let _ = main_win.hide();
                    }
                    sync_side_effects_and_emit(&app_async);
                }

                if st.orb_gen.load(Ordering::SeqCst) != gen {
                    continue;
                }

                // Destroy on-demand orb shortly after IPC returns to release its ~30MB renderer process.
                if app_async.get_webview_window("orb").is_some() {
                    let app_destroy = app_async.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        let st2 = app_destroy.state::<Arc<AppState>>();
                        let _guard = st2.orb_lifecycle_lock.lock().await;
                        if st2.exiting.load(Ordering::SeqCst)
                            || st2.orb_gen.load(Ordering::SeqCst) != gen
                        {
                            return;
                        }
                        if let Some(orb_win) = app_destroy.get_webview_window("orb") {
                            let _ = tokio::task::spawn_blocking(move || orb_win.destroy()).await;
                        }
                    });
                }
                return;
            }
        }
    });
}

pub(crate) fn do_collapse_to_orb(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if state.exiting.load(Ordering::SeqCst) {
        return;
    }

    let main_rect = app.get_webview_window("main").and_then(|main_win| {
        let pos = main_win.outer_position().ok()?;
        let size = main_win.outer_size().ok()?;
        Some((pos.x, pos.y, size.width as i32, size.height as i32))
    });

    let (init_w, init_h) = orb_physical_size(app);
    {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        state.orb_gen.fetch_add(1, Ordering::SeqCst);
        if g.orb.pos.is_none() {
            if let Some((mx, my, mw, mh)) = main_rect {
                let cx = mx + (mw - init_w) / 2;
                let cy = my + (mh - init_h) / 2;
                g.orb.pos = Some(clamp_orb_to_monitor(cx, cy, init_w, init_h));
            }
        }
        g.collapsed = true;
        g.main_visible = false;
        g.orb.peeked = false;
        g.orb.dragging = false;
        g.orb.wait_hover_leave = false;
    }

    schedule_orb_reconcile(app);
}

pub(crate) fn do_expand_from_orb(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        state.orb_gen.fetch_add(1, Ordering::SeqCst);
        g.collapsed = false;
        g.main_visible = true;
        g.orb.peeked = false;
        g.orb.dragging = false;
    }

    schedule_orb_reconcile(app);
}

pub(crate) fn do_hide_to_tray(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut g = state.inner.lock().unwrap();
        if state.exiting.load(Ordering::SeqCst) {
            return;
        }
        state.orb_gen.fetch_add(1, Ordering::SeqCst);
        g.collapsed = false;
        g.main_visible = false;
        g.orb.peeked = false;
        g.orb.dragging = false;
    }

    schedule_orb_reconcile(app);
}

pub(crate) fn toggle_panel_visibility(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let desired_main_visible = {
        let g = state.inner.lock().unwrap();
        g.main_visible && !g.collapsed
    };
    let is_minimized = app
        .get_webview_window("main")
        .and_then(|w| w.is_minimized().ok())
        .unwrap_or(false);
    if desired_main_visible && !is_minimized {
        do_collapse_to_orb(app);
    } else {
        do_expand_from_orb(app);
    }
}

static ORB_HOVER_ALIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

struct OrbHoverAliveGuard;

impl Drop for OrbHoverAliveGuard {
    fn drop(&mut self) {
        ORB_HOVER_ALIVE.store(false, Ordering::SeqCst);
    }
}

/// Drives edge-dock hover peek AND self-heals orb visibility/TOPMOST/bounds while collapsed.
/// Sleeps with zero CPU wakeups whenever the main panel is visible or hidden to tray.
/// Idempotent: calling again while already running is a no-op; revives cleanly if previously exited.
pub(crate) fn spawn_orb_hover_task(app: AppHandle) {
    if ORB_HOVER_ALIVE.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _alive_guard = OrbHoverAliveGuard;
        let notify = Arc::clone(&app.state::<Arc<AppState>>().orb_hover_notify);
        let watchdog_interval = Duration::from_millis(1500);
        let mut last_watchdog = Instant::now();

        loop {
            let state = app.state::<Arc<AppState>>();
            if state.exiting.load(Ordering::Relaxed) {
                break;
            }

            let orb_state = {
                let g = state.inner.lock().unwrap();
                if !g.collapsed || g.orb.dragging {
                    None
                } else {
                    Some((
                        g.orb.dock_edge.clone(),
                        g.orb.pos.unwrap_or((0, 0)),
                        g.orb.dock_anchor,
                        g.orb.peeked,
                        g.orb.wait_hover_leave,
                    ))
                }
            };

            let Some((dock_edge, ref_pt, dock_anchor, was_peeked, wait_leave)) = orb_state else {
                // Sleep until orb collapses, stops dragging, or app exits (0 wakeups when idle)
                notify.notified().await;
                last_watchdog = Instant::now();
                continue;
            };

            // Wait quietly if the on-demand orb window is still initializing or already torn down
            if app.get_webview_window("orb").is_none() {
                notify.notified().await;
                last_watchdog = Instant::now();
                continue;
            }

            // Periodic self-healing watchdog: restores orb if Win+D hid it, re-clamps after
            // monitor hotplug/sleep-wake, and reasserts HWND_TOPMOST above taskbar & screen alerts.
            if last_watchdog.elapsed() >= watchdog_interval {
                let _lifecycle = state.orb_lifecycle_lock.lock().await;
                let active_peek = {
                    let g = state.inner.lock().unwrap();
                    if !state.exiting.load(Ordering::SeqCst) && g.collapsed && !g.orb.dragging {
                        Some(g.orb.peeked)
                    } else {
                        None
                    }
                };
                if let Some(cur_peek) = active_peek {
                    ensure_orb_visible_and_positioned(&app, &state, cur_peek);
                }
                last_watchdog = Instant::now();
            }

            let Some(edge) = dock_edge else {
                tokio::select! {
                    _ = tokio::time::sleep(watchdog_interval) => {}
                    _ = notify.notified() => {}
                }
                continue;
            };

            let (win_w, win_h) = orb_physical_size(&app);
            let mon = monitor_work_area_for_point(ref_pt.0 + win_w / 2, ref_pt.1 + win_h / 2);
            let anchor = dock_anchor.unwrap_or_else(|| {
                if edge == "left" || edge == "right" {
                    mon.y + (mon.height - win_h) / 2
                } else {
                    mon.x + (mon.width - win_w) / 2
                }
            });

            if let Some(cursor) = get_cursor_pos() {
                let inside =
                    is_cursor_in_dock_hover(cursor, &edge, anchor, (win_w, win_h), mon, was_peeked);
                if wait_leave {
                    // Right after docking on drag release, keep the orb snapped to the edge
                    // until the user moves the cursor away; next hover will smoothly pop it out.
                    if !inside {
                        state.inner.lock().unwrap().orb.wait_hover_leave = false;
                    }
                } else if inside != was_peeked {
                    let (wx, wy) = dock_orb_position(&edge, anchor, win_w, win_h, mon, inside);
                    {
                        let mut g = state.inner.lock().unwrap();
                        g.orb.peeked = inside;
                        g.orb.pos = Some((wx, wy));
                    }
                    set_orb_physical_position(&app, wx, wy);
                    let _ = app.emit(
                        "orb-dock-changed",
                        OrbDockPayload {
                            dock_edge: Some(edge),
                            peeked: inside,
                        },
                    );
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(80)) => {}
                _ = notify.notified() => {}
            }
        }
    });
}

#[tauri::command]
pub async fn cmd_collapse_to_orb(app: AppHandle) {
    do_collapse_to_orb(&app);
}

#[tauri::command]
pub async fn cmd_expand_from_orb(app: AppHandle) {
    do_expand_from_orb(&app);
}

#[tauri::command]
pub fn cmd_orb_drag_start(app: AppHandle, state: State<'_, Arc<AppState>>) {
    let Some((cx, cy)) = get_cursor_pos() else {
        return;
    };
    let (win_w, win_h) = orb_physical_size(&app);
    // Center the sphere directly under the cursor so dragging from a docked edge
    // never jumps awkwardly when `dock_edge` transitions to `None`.
    let start_x = cx - win_w / 2;
    let start_y = cy - win_h / 2;
    {
        let mut g = state.inner.lock().unwrap();
        g.orb.dragging = true;
        g.orb.peeked = true;
        g.orb.wait_hover_leave = false;
        g.orb.dock_edge = None;
        g.orb.drag_offset = (win_w / 2, win_h / 2);
        g.orb.pos = Some((start_x, start_y));
    }
    set_orb_physical_position(&app, start_x, start_y);
    let _ = app.emit(
        "orb-dock-changed",
        OrbDockPayload {
            dock_edge: None,
            peeked: true,
        },
    );
}

#[tauri::command]
pub fn cmd_orb_drag_move(app: AppHandle, state: State<'_, Arc<AppState>>) {
    let Some((cx, cy)) = get_cursor_pos() else {
        return;
    };
    let (nx, ny) = {
        let mut g = state.inner.lock().unwrap();
        if !g.orb.dragging {
            return;
        }
        let x = cx - g.orb.drag_offset.0;
        let y = cy - g.orb.drag_offset.1;
        g.orb.pos = Some((x, y));
        (x, y)
    };
    set_orb_physical_position(&app, nx, ny);
}

#[tauri::command]
pub fn cmd_orb_drag_end(app: AppHandle, state: State<'_, Arc<AppState>>) {
    let (win_w, win_h) = orb_physical_size(&app);
    let cursor = get_cursor_pos();
    let _cfg_io = state.config_io_lock.lock().unwrap();
    let (final_pos, dock_edge, cfg_save) = {
        let mut g = state.inner.lock().unwrap();
        g.orb.dragging = false;
        g.orb.peeked = false;
        let (x, y) = g.orb.pos.unwrap_or((100, 100));
        let (edge, mon) = detect_dock_edge_for_cursor(x, y, win_w, win_h, cursor);

        let (nx, ny) = if let Some(ref e) = edge {
            let anchor = if e == "left" || e == "right" {
                y.clamp(mon.y, (mon.bottom() - win_h).max(mon.y))
            } else {
                x.clamp(mon.x, (mon.right() - win_w).max(mon.x))
            };
            g.orb.dock_edge = Some(e.clone());
            g.orb.dock_anchor = Some(anchor);
            g.orb.wait_hover_leave = true;
            let pos = dock_orb_position(e, anchor, win_w, win_h, mon, false);
            g.orb.pos = Some(pos);
            pos
        } else {
            g.orb.dock_edge = None;
            g.orb.dock_anchor = None;
            g.orb.wait_hover_leave = false;
            let pos = clamp_orb_to_monitor(x, y, win_w, win_h);
            g.orb.pos = Some(pos);
            pos
        };

        let dock_edge_clone = g.orb.dock_edge.clone();
        let dock_anchor_val = g.orb.dock_anchor;
        let cfg_clone = if let Some(ref mut cfg) = g.config {
            cfg.window.orb_x = Some(nx);
            cfg.window.orb_y = Some(ny);
            cfg.window.orb_dock = dock_edge_clone.clone();
            cfg.window.orb_anchor = dock_anchor_val;
            Some(cfg.clone())
        } else {
            None
        };

        ((nx, ny), dock_edge_clone, cfg_clone)
    };

    set_orb_physical_position(&app, final_pos.0, final_pos.1);
    if let Some(cfg) = cfg_save {
        let _ = save_config(&cfg, None);
    }
    state.wake_orb_hover();
    let _ = app.emit(
        "orb-dock-changed",
        OrbDockPayload {
            dock_edge,
            peeked: false,
        },
    );
    sync_side_effects_and_emit(&app);
}

#[tauri::command]
pub fn cmd_orb_context_menu(app: AppHandle, state: State<'_, Arc<AppState>>) {
    let (level, db_display, alert_muted) = {
        let g = state.inner.lock().unwrap();
        let (lvl, db) = g
            .last_poll
            .as_ref()
            .map(|p| (p.level, p.db_display.clone()))
            .unwrap_or((EnvLevel::Unknown, "—".to_string()));
        (lvl, db, g.alert_muted)
    };
    let status_text = format!("当前：{} · {}", level.short_label(), db_display);
    if let Ok(menu) = build_orb_context_menu(&app, &status_text, level == EnvLevel::Prod, alert_muted)
    {
        if let Some(orb_win) = app.get_webview_window("orb") {
            let _ = orb_win.popup_menu(&menu);
        }
    }
}
