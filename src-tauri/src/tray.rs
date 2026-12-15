use crate::evaluator::EnvLevel;
use crate::win_native::monitor::ScreenRect;
use crate::win_native::taskbar::tray_icon_physical_size;
use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Position, Runtime, Size};

const TRAY_DEV_PNG: &[u8] = include_bytes!("../icons/tray-dev.png");
const TRAY_PROD_PNG: &[u8] = include_bytes!("../icons/tray-prod.png");
const TRAY_UNKNOWN_PNG: &[u8] = include_bytes!("../icons/tray-unknown.png");
const TRAY_ERROR_PNG: &[u8] = include_bytes!("../icons/tray-error.png");

#[derive(Debug, Clone, PartialEq, Eq)]
struct TraySignature {
    level: EnvLevel,
    icon_px: u32,
    db_display: String,
    alert_muted: bool,
    dashboard_visible: bool,
}

static ICON_CACHE: OnceLock<Mutex<HashMap<(EnvLevel, u32), Image<'static>>>> = OnceLock::new();
static LAST_TRAY_SIG: OnceLock<Mutex<Option<TraySignature>>> = OnceLock::new();
static SUPPRESS_NEXT_TRAY_LEFT_UP: AtomicBool = AtomicBool::new(false);

fn cached_status_icon(level: EnvLevel, target_px: u32) -> Image<'static> {
    let cache = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap();
    if let Some(img) = guard.get(&(level, target_px)) {
        return img.clone();
    }
    let rendered = render_status_icon_at_size(level, target_px);
    guard.insert((level, target_px), rendered.clone());
    rendered
}

pub const TRAY_ID: &str = "envguard-tray";
pub const MENU_STATUS: &str = "tray-status";
pub const MENU_SHOW_MAIN: &str = "tray-show-main";
pub const MENU_QUICK_DEV: &str = "tray-quick-dev";
pub const MENU_TOGGLE_ALERT: &str = "tray-toggle-alert";
pub const MENU_OPEN_BACKUPS: &str = "tray-open-backups";
pub const MENU_QUIT: &str = "tray-quit";

#[inline]
fn lanczos3(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        1.0
    } else if ax < 3.0 {
        let px = PI * ax;
        let px3 = px / 3.0;
        (px.sin() / px) * (px3.sin() / px3)
    } else {
        0.0
    }
}

/// Premultiplied-alpha separable Lanczos-3 downsampler for razor-sharp 1:1 HiDPI tray icons
/// without Windows GDI nearest-neighbor aliasing or dark corner fringes.
fn resize_rgba_lanczos3(src: &[u8], src_w: usize, src_h: usize, dst_size: usize) -> Vec<u8> {
    if src_w == dst_size && src_h == dst_size {
        return src.to_vec();
    }

    // 1. Convert source to premultiplied linear-ish float RGBA [0, 1]
    let mut premul = vec![[0.0f32; 4]; src_w * src_h];
    for i in 0..(src_w * src_h) {
        let a = src[i * 4 + 3] as f32 / 255.0;
        premul[i] = [
            (src[i * 4] as f32 / 255.0) * a,
            (src[i * 4 + 1] as f32 / 255.0) * a,
            (src[i * 4 + 2] as f32 / 255.0) * a,
            a,
        ];
    }

    // 2. Horizontal pass: src_w x src_h -> dst_size x src_h
    let scale_x = src_w as f32 / dst_size as f32;
    let support_x = (3.0 * scale_x.max(1.0)).ceil();
    let inv_scale_x = 1.0 / scale_x.max(1.0);
    let mut horiz = vec![[0.0f32; 4]; dst_size * src_h];

    for dx in 0..dst_size {
        let center = (dx as f32 + 0.5) * scale_x - 0.5;
        let left = (center - support_x).floor().max(0.0) as usize;
        let right = (center + support_x).ceil().min((src_w - 1) as f32) as usize;
        let mut weights = Vec::with_capacity(right - left + 1);
        let mut w_sum = 0.0f32;
        for sx in left..=right {
            let w = lanczos3((sx as f32 - center) * inv_scale_x);
            weights.push((sx, w));
            w_sum += w;
        }
        let inv_w = if w_sum.abs() > 1e-6 { 1.0 / w_sum } else { 1.0 };

        for y in 0..src_h {
            let row_off = y * src_w;
            let mut acc = [0.0f32; 4];
            for &(sx, w) in &weights {
                let p = premul[row_off + sx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let out = &mut horiz[y * dst_size + dx];
            out[0] = acc[0] * inv_w;
            out[1] = acc[1] * inv_w;
            out[2] = acc[2] * inv_w;
            out[3] = acc[3] * inv_w;
        }
    }

    // 3. Vertical pass: dst_size x src_h -> dst_size x dst_size
    let scale_y = src_h as f32 / dst_size as f32;
    let support_y = (3.0 * scale_y.max(1.0)).ceil();
    let inv_scale_y = 1.0 / scale_y.max(1.0);
    let mut out_f = vec![[0.0f32; 4]; dst_size * dst_size];

    for dy in 0..dst_size {
        let center = (dy as f32 + 0.5) * scale_y - 0.5;
        let top = (center - support_y).floor().max(0.0) as usize;
        let bot = (center + support_y).ceil().min((src_h - 1) as f32) as usize;
        let mut weights = Vec::with_capacity(bot - top + 1);
        let mut w_sum = 0.0f32;
        for sy in top..=bot {
            let w = lanczos3((sy as f32 - center) * inv_scale_y);
            weights.push((sy, w));
            w_sum += w;
        }
        let inv_w = if w_sum.abs() > 1e-6 { 1.0 / w_sum } else { 1.0 };

        for dx in 0..dst_size {
            let mut acc = [0.0f32; 4];
            for &(sy, w) in &weights {
                let p = horiz[sy * dst_size + dx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let a = (acc[3] * inv_w).clamp(0.0, 1.0);
            // Suppress tiny Lanczos-3 side-lobe ringing (< 2% opacity) outside transparent corners
            if a >= 0.02 {
                out_f[dy * dst_size + dx] = [
                    ((acc[0] * inv_w) / a).clamp(0.0, 1.0),
                    ((acc[1] * inv_w) / a).clamp(0.0, 1.0),
                    ((acc[2] * inv_w) / a).clamp(0.0, 1.0),
                    a,
                ];
            }
        }
    }

    // 4. Gentle optical crispness pass for small physical tray sizes (<= 32px)
    let mut final_rgba = vec![0u8; dst_size * dst_size * 4];
    let sharpen = if dst_size <= 24 {
        0.26f32
    } else if dst_size <= 32 {
        0.16f32
    } else {
        0.0f32
    };

    for y in 0..dst_size {
        for x in 0..dst_size {
            let idx = y * dst_size + x;
            let p = out_f[idx];
            let (mut r, mut g, mut b, a) = (p[0], p[1], p[2], p[3]);

            if sharpen > 0.0 && a > 0.5 && x > 0 && x + 1 < dst_size && y > 0 && y + 1 < dst_size {
                let n0 = out_f[idx - 1];
                let n1 = out_f[idx + 1];
                let n2 = out_f[idx - dst_size];
                let n3 = out_f[idx + dst_size];
                if n0[3] > 0.5 && n1[3] > 0.5 && n2[3] > 0.5 && n3[3] > 0.5 {
                    let avg_r = (n0[0] + n1[0] + n2[0] + n3[0]) * 0.25;
                    let avg_g = (n0[1] + n1[1] + n2[1] + n3[1]) * 0.25;
                    let avg_b = (n0[2] + n1[2] + n2[2] + n3[2]) * 0.25;
                    r = (r + (r - avg_r) * sharpen).clamp(0.0, 1.0);
                    g = (g + (g - avg_g) * sharpen).clamp(0.0, 1.0);
                    b = (b + (b - avg_b) * sharpen).clamp(0.0, 1.0);
                }
            }

            let off = idx * 4;
            final_rgba[off] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            final_rgba[off + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            final_rgba[off + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            final_rgba[off + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    final_rgba
}

/// Render the full Sentinel Owl tray icon directly at `target_px x target_px`
/// (exact 1:1 `SM_CXSMICON` physical size so Windows performs zero GDI downscaling).
pub fn render_status_icon_at_size(level: EnvLevel, target_px: u32) -> Image<'static> {
    let png_bytes = match level {
        EnvLevel::Dev => TRAY_DEV_PNG,
        EnvLevel::Prod => TRAY_PROD_PNG,
        EnvLevel::Unknown => TRAY_UNKNOWN_PNG,
        EnvLevel::Error => TRAY_ERROR_PNG,
    };
    let decoded = Image::from_bytes(png_bytes).expect("embedded tray PNG must decode cleanly");
    let dst_px = target_px.clamp(16, 64) as usize;
    let rgba = resize_rgba_lanczos3(
        decoded.rgba(),
        decoded.width() as usize,
        decoded.height() as usize,
        dst_px,
    );
    Image::new_owned(rgba, dst_px as u32, dst_px as u32)
}

/// Render the full Sentinel Owl tray icon at the current Windows taskbar DPI's exact icon size.
pub fn render_status_icon(level: EnvLevel) -> Image<'static> {
    render_status_icon_at_size(level, tray_icon_physical_size())
}

pub fn build_tray_menu<R: Runtime>(
    app: &AppHandle<R>,
    status_text: &str,
    is_prod: bool,
    alert_muted: bool,
    dashboard_visible: bool,
) -> tauri::Result<Menu<R>> {
    let status_item = MenuItem::with_id(app, MENU_STATUS, status_text, false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let show_main = MenuItem::with_id(
        app,
        MENU_SHOW_MAIN,
        if dashboard_visible {
            "收起主面板"
        } else {
            "打开主面板"
        },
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
            &quick_dev,
            &toggle_alert,
            &sep2,
            &open_backups,
            &quit,
        ],
    )
}

pub fn init_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_tray_menu(app, "EnvGuard · 初始化中…", false, false, true)?;
    let icon = cached_status_icon(EnvLevel::Dev, tray_icon_physical_size());

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("EnvGuard")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Down,
                ..
            } => {
                SUPPRESS_NEXT_TRAY_LEFT_UP.store(false, Ordering::SeqCst);
            }
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                // Suppress the trailing WM_LBUTTONUP that follows WM_LBUTTONDBLCLK
                // so double-clicking the tray icon stays in Dashboard instead of toggling Flyout.
                SUPPRESS_NEXT_TRAY_LEFT_UP.store(true, Ordering::SeqCst);
                crate::panel::do_show_dashboard(tray.app_handle());
            }
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } => {
                if SUPPRESS_NEXT_TRAY_LEFT_UP.swap(false, Ordering::SeqCst) {
                    return;
                }
                let anchor = match (rect.position, rect.size) {
                    (Position::Physical(pos), Size::Physical(sz))
                        if sz.width > 0 && sz.height > 0 =>
                    {
                        Some(ScreenRect {
                            x: pos.x,
                            y: pos.y,
                            width: sz.width as i32,
                            height: sz.height as i32,
                        })
                    }
                    _ => None,
                };
                crate::panel::handle_tray_left_click(tray.app_handle(), anchor);
            }
            _ => {}
        })
        .build(app)?;

    Ok(())
}

pub fn reset_tray_sig() {
    if let Some(m) = LAST_TRAY_SIG.get() {
        *m.lock().unwrap() = None;
    }
}

pub fn refresh_tray_metrics<R: Runtime>(app: &AppHandle<R>) {
    let icon_px = tray_icon_physical_size();
    let sig_mutex = LAST_TRAY_SIG.get_or_init(|| Mutex::new(None));
    let level_to_update = {
        let mut guard = sig_mutex.lock().unwrap();
        if let Some(ref mut prev) = *guard {
            if prev.icon_px == icon_px {
                None
            } else {
                prev.icon_px = icon_px;
                Some(prev.level)
            }
        } else {
            Some(EnvLevel::Dev)
        }
    };
    if let Some(level) = level_to_update {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let _ = tray.set_icon(Some(cached_status_icon(level, icon_px)));
        }
    }
}

pub fn update_tray<R: Runtime>(
    app: &AppHandle<R>,
    level: EnvLevel,
    db_display: &str,
    alert_muted: bool,
    dashboard_visible: bool,
) {
    let icon_px = tray_icon_physical_size();
    let next_sig = TraySignature {
        level,
        icon_px,
        db_display: db_display.to_string(),
        alert_muted,
        dashboard_visible,
    };
    let sig_mutex = LAST_TRAY_SIG.get_or_init(|| Mutex::new(None));
    let (icon_changed, unchanged) = {
        let mut guard = sig_mutex.lock().unwrap();
        let prev = guard.as_ref();
        if prev == Some(&next_sig) {
            (false, true)
        } else {
            let ic = prev
                .map(|p| p.level != level || p.icon_px != icon_px)
                .unwrap_or(true);
            *guard = Some(next_sig);
            (ic, false)
        }
    };
    if unchanged {
        return;
    }

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if icon_changed {
            let _ = tray.set_icon(Some(cached_status_icon(level, icon_px)));
        }
        let tooltip = format!("EnvGuard · {} ({})", level.short_label(), db_display);
        let _ = tray.set_tooltip(Some(&tooltip));
        let status_text = format!("当前：{} · {}", level.short_label(), db_display);
        if let Ok(menu) = build_tray_menu(
            app,
            &status_text,
            level == EnvLevel::Prod,
            alert_muted,
            dashboard_visible,
        ) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_crisp_full_owl_tray_icons_at_exact_dpi_sizes() {
        let levels = [
            EnvLevel::Dev,
            EnvLevel::Prod,
            EnvLevel::Unknown,
            EnvLevel::Error,
        ];
        for px in [16u32, 20, 24, 32] {
            let mut rendered = Vec::new();
            for level in levels {
                let img = render_status_icon_at_size(level, px);
                assert_eq!(img.width(), px);
                assert_eq!(img.height(), px);
                let rgba = img.rgba();
                assert_eq!(rgba.len(), (px * px * 4) as usize);
                // Transparent outer corners of squircle, opaque owl center
                assert_eq!(rgba[3], 0, "top-left corner must stay transparent at {px}px");
                let center_off = (((px / 2) * px + (px / 2)) * 4) as usize;
                assert_eq!(rgba[center_off + 3], 255, "center must be opaque at {px}px");
                rendered.push((level, rgba.to_vec()));
            }
            for i in 0..rendered.len() {
                for j in (i + 1)..rendered.len() {
                    assert_ne!(
                        rendered[i].1, rendered[j].1,
                        "icons for {:?} and {:?} at {px}px must differ",
                        rendered[i].0, rendered[j].0
                    );
                }
            }
        }
    }
}
