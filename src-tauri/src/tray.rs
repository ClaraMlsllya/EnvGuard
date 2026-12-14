use crate::evaluator::EnvLevel;
use std::sync::{Mutex, OnceLock};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Runtime};

#[derive(Debug, Clone, PartialEq, Eq)]
struct TraySignature {
    level: EnvLevel,
    db_display: String,
    alert_muted: bool,
    collapsed: bool,
}

static ICON_DEV: OnceLock<Image<'static>> = OnceLock::new();
static ICON_PROD: OnceLock<Image<'static>> = OnceLock::new();
static ICON_UNKNOWN: OnceLock<Image<'static>> = OnceLock::new();
static ICON_ERROR: OnceLock<Image<'static>> = OnceLock::new();
static LAST_TRAY_SIG: OnceLock<Mutex<Option<TraySignature>>> = OnceLock::new();

fn cached_status_icon(level: EnvLevel) -> Image<'static> {
    let slot = match level {
        EnvLevel::Dev => &ICON_DEV,
        EnvLevel::Prod => &ICON_PROD,
        EnvLevel::Unknown => &ICON_UNKNOWN,
        EnvLevel::Error => &ICON_ERROR,
    };
    slot.get_or_init(|| render_status_icon(level)).clone()
}

pub const TRAY_ID: &str = "envguard-tray";
pub const MENU_STATUS: &str = "tray-status";
pub const MENU_SHOW_MAIN: &str = "tray-show-main";
pub const MENU_TOGGLE_ORB: &str = "tray-toggle-orb";
pub const MENU_QUICK_DEV: &str = "tray-quick-dev";
pub const MENU_TOGGLE_ALERT: &str = "tray-toggle-alert";
pub const MENU_OPEN_BACKUPS: &str = "tray-open-backups";
pub const MENU_QUIT: &str = "tray-quit";

fn dist_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

/// Render a razor-sharp 64x64 4x4-SSAA SDF status icon in memory for Windows HiDPI tray.
pub fn render_status_icon(level: EnvLevel) -> Image<'static> {
    const SIZE: usize = 64;
    const SAMPLES: usize = 4;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    // Vibrant modern vertical gradient stops per environment level
    let (top_rgb, bot_rgb, border_rgb) = match level {
        EnvLevel::Dev => ((58.0f32, 224.0, 126.0), (16.0f32, 148.0, 74.0), (166.0f32, 255.0, 198.0)),
        EnvLevel::Prod => ((255.0f32, 84.0, 84.0), (196.0f32, 20.0, 36.0), (255.0f32, 168.0, 168.0)),
        EnvLevel::Unknown => ((255.0f32, 190.0, 76.0), (222.0f32, 114.0, 14.0), (255.0f32, 228.0, 170.0)),
        EnvLevel::Error => ((138.0f32, 156.0, 168.0), (74.0f32, 92.0, 104.0), (196.0f32, 210.0, 218.0)),
    };

    let inv_size = 1.0 / SIZE as f32;
    let inv_samples = 1.0 / (SAMPLES * SAMPLES) as f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    // Normalized coordinates in [-1, 1]
                    let u = ((x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * inv_size) * 2.0 - 1.0;
                    let v = ((y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * inv_size) * 2.0 - 1.0;

                    let r_len = (u * u + v * v).sqrt();
                    let circle_radius = 0.90;
                    if r_len > circle_radius {
                        continue;
                    }

                    // Background vertical gradient
                    let t = ((v + circle_radius) / (2.0 * circle_radius)).clamp(0.0, 1.0);
                    let mut r = top_rgb.0 + (bot_rgb.0 - top_rgb.0) * t;
                    let mut g = top_rgb.1 + (bot_rgb.1 - top_rgb.1) * t;
                    let mut b = top_rgb.2 + (bot_rgb.2 - top_rgb.2) * t;

                    // Crisp subtle rim highlight on outer edge
                    if r_len > circle_radius - 0.085 {
                        let rim_mix = 0.28 * (1.0 - t * 0.6);
                        r = r + (border_rgb.0 - r) * rim_mix;
                        g = g + (border_rgb.1 - g) * rim_mix;
                        b = b + (border_rgb.2 - b) * rim_mix;
                    }

                    // Clean centered glyph via SDF (always razor-sharp at 16px/24px)
                    let in_glyph = match level {
                        EnvLevel::Dev => {
                            // Crisp rounded checkmark ✓
                            let d1 = dist_segment(u, v, -0.36, 0.02, -0.08, 0.30);
                            let d2 = dist_segment(u, v, -0.08, 0.30, 0.40, -0.26);
                            d1.min(d2) <= 0.135
                        }
                        EnvLevel::Prod => {
                            // Crisp bold exclamation mark !
                            let stem = dist_segment(u, v, 0.0, -0.40, 0.0, 0.06) <= 0.135;
                            let dot = ((u * u) + (v - 0.36) * (v - 0.36)).sqrt() <= 0.135;
                            stem || dot
                        }
                        EnvLevel::Unknown => {
                            // Crisp three horizontal dots • • •
                            let d_left = ((u + 0.38).powi(2) + v * v).sqrt() <= 0.125;
                            let d_mid = (u * u + v * v).sqrt() <= 0.125;
                            let d_right = ((u - 0.38).powi(2) + v * v).sqrt() <= 0.125;
                            d_left || d_mid || d_right
                        }
                        EnvLevel::Error => {
                            // Crisp rounded cross ×
                            let d1 = dist_segment(u, v, -0.28, -0.28, 0.28, 0.28);
                            let d2 = dist_segment(u, v, 0.28, -0.28, -0.28, 0.28);
                            d1.min(d2) <= 0.13
                        }
                    };

                    if in_glyph {
                        r = 255.0;
                        g = 255.0;
                        b = 255.0;
                    }

                    acc_r += r;
                    acc_g += g;
                    acc_b += b;
                    acc_a += 1.0;
                }
            }

            let off = (y * SIZE + x) * 4;
            if acc_a > 0.0 {
                rgba[off] = (acc_r / acc_a).clamp(0.0, 255.0) as u8;
                rgba[off + 1] = (acc_g / acc_a).clamp(0.0, 255.0) as u8;
                rgba[off + 2] = (acc_b / acc_a).clamp(0.0, 255.0) as u8;
                rgba[off + 3] = ((acc_a * inv_samples) * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }

    Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

pub fn build_tray_menu<R: Runtime>(
    app: &AppHandle<R>,
    status_text: &str,
    is_prod: bool,
    alert_muted: bool,
    collapsed: bool,
) -> tauri::Result<Menu<R>> {
    let status_item = MenuItem::with_id(app, MENU_STATUS, status_text, false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let show_main = MenuItem::with_id(app, MENU_SHOW_MAIN, "显示主窗口", true, None::<&str>)?;
    let toggle_orb = MenuItem::with_id(
        app,
        MENU_TOGGLE_ORB,
        if collapsed { "展开主面板" } else { "收起为悬浮球" },
        true,
        None::<&str>,
    )?;
    let quick_dev = MenuItem::with_id(
        app,
        MENU_QUICK_DEV,
        "一键切回开发环境",
        is_prod,
        None::<&str>,
    )?;
    let toggle_alert = MenuItem::with_id(
        app,
        MENU_TOGGLE_ALERT,
        if alert_muted {
            "恢复生产全屏警示"
        } else {
            "暂停生产全屏警示"
        },
        true,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let open_backups =
        MenuItem::with_id(app, MENU_OPEN_BACKUPS, "打开备份文件夹", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "退出 EnvGuard", true, None::<&str>)?;

    Menu::with_items(
        app,
        &[
            &status_item,
            &sep1,
            &show_main,
            &toggle_orb,
            &quick_dev,
            &toggle_alert,
            &sep2,
            &open_backups,
            &quit,
        ],
    )
}

pub fn build_orb_context_menu<R: Runtime>(
    app: &AppHandle<R>,
    status_text: &str,
    is_prod: bool,
    alert_muted: bool,
) -> tauri::Result<Menu<R>> {
    let status_item = MenuItem::with_id(app, MENU_STATUS, status_text, false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let expand = MenuItem::with_id(app, MENU_SHOW_MAIN, "展开主面板", true, None::<&str>)?;
    let quick_dev = MenuItem::with_id(
        app,
        MENU_QUICK_DEV,
        "一键切回开发环境",
        is_prod,
        None::<&str>,
    )?;
    let toggle_alert = MenuItem::with_id(
        app,
        MENU_TOGGLE_ALERT,
        if alert_muted {
            "恢复生产全屏警示"
        } else {
            "暂停生产全屏警示"
        },
        true,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "退出 EnvGuard", true, None::<&str>)?;

    Menu::with_items(
        app,
        &[
            &status_item,
            &sep1,
            &expand,
            &quick_dev,
            &toggle_alert,
            &sep2,
            &quit,
        ],
    )
}

pub fn init_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let menu = build_tray_menu(app, "EnvGuard · 初始化中…", false, false, false)?;
    let icon = cached_status_icon(EnvLevel::Unknown);

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("EnvGuard")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let _ = app.emit("tray-restore-requested", ());
            }
        })
        .build(app)?;

    Ok(())
}

pub fn reset_tray_sig() {
    if let Some(m) = LAST_TRAY_SIG.get() {
        *m.lock().unwrap() = None;
    }
}

pub fn update_tray<R: Runtime>(
    app: &AppHandle<R>,
    level: EnvLevel,
    db_display: &str,
    alert_muted: bool,
    collapsed: bool,
) {
    let next_sig = TraySignature {
        level,
        db_display: db_display.to_string(),
        alert_muted,
        collapsed,
    };
    let sig_mutex = LAST_TRAY_SIG.get_or_init(|| Mutex::new(None));
    let (icon_changed, unchanged) = {
        let mut guard = sig_mutex.lock().unwrap();
        let prev = guard.as_ref();
        if prev == Some(&next_sig) {
            (false, true)
        } else {
            let ic = prev.map(|p| p.level != level).unwrap_or(true);
            *guard = Some(next_sig);
            (ic, false)
        }
    };
    if unchanged {
        return;
    }

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if icon_changed {
            let _ = tray.set_icon(Some(cached_status_icon(level)));
        }
        let tooltip = format!("EnvGuard · {} ({})", level.short_label(), db_display);
        let _ = tray.set_tooltip(Some(&tooltip));
        let status_text = format!("当前：{} · {}", level.short_label(), db_display);
        if let Ok(menu) = build_tray_menu(
            app,
            &status_text,
            level == EnvLevel::Prod,
            alert_muted,
            collapsed,
        ) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}
