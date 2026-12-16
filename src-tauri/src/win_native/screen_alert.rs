//! Multi-monitor click-through layered windows forming:
//! 1. A glowing red flowing border around every monitor;
//! 2. Sparse diagonal tiled translucent watermarks ("生产环境" + optional DB name).
//!
//! Built directly on Win32 `UpdateLayeredWindow` (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`)
//! instead of full-screen transparent WebView2 windows: ultra-low RAM, true click-through, zero focus theft.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertStyle {
    pub border_enabled: bool,
    pub watermark_enabled: bool,
    pub watermark_opacity: u8, // 5..=40 (%)
    pub watermark_text: String,
    pub watermark_subtext: Option<String>,
}

impl Default for AlertStyle {
    fn default() -> Self {
        Self {
            border_enabled: true,
            watermark_enabled: true,
            watermark_opacity: 15,
            watermark_text: "生产环境".to_string(),
            watermark_subtext: None,
        }
    }
}

impl AlertStyle {
    pub fn has_any_visual(&self) -> bool {
        self.border_enabled || self.watermark_enabled
    }
}

#[derive(Debug, Clone)]
enum AlertCmd {
    Show(AlertStyle),
    Hide,
    Shutdown,
}

pub struct ScreenAlertController {
    tx: mpsc::Sender<AlertCmd>,
    active: Arc<AtomicBool>,
    main_hwnd: Arc<AtomicIsize>,
}

impl ScreenAlertController {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<AlertCmd>();
        let active = Arc::new(AtomicBool::new(false));
        let main_hwnd = Arc::new(AtomicIsize::new(0));
        let active_clone = Arc::clone(&active);
        let main_hwnd_clone = Arc::clone(&main_hwnd);

        #[cfg(target_os = "windows")]
        {
            std::thread::Builder::new()
                .name("envguard-screen-alert".into())
                .spawn(move || {
                    win_impl::run_alert_thread(rx, active_clone, main_hwnd_clone);
                })
                .ok();
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = main_hwnd_clone;
            std::thread::spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        AlertCmd::Show(style) => {
                            active_clone.store(style.has_any_visual(), Ordering::Relaxed);
                        }
                        AlertCmd::Hide => active_clone.store(false, Ordering::Relaxed),
                        AlertCmd::Shutdown => break,
                    }
                }
            });
        }

        Self {
            tx,
            active,
            main_hwnd,
        }
    }

    pub fn set_main_hwnd(&self, hwnd: isize) {
        self.main_hwnd.store(hwnd, Ordering::SeqCst);
    }

    pub fn show(&self, style: AlertStyle) {
        if style.has_any_visual() {
            let _ = self.tx.send(AlertCmd::Show(style));
        } else {
            let _ = self.tx.send(AlertCmd::Hide);
        }
    }

    pub fn hide(&self) {
        let _ = self.tx.send(AlertCmd::Hide);
    }

    pub fn is_visible(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(AlertCmd::Shutdown);
    }
}

impl Default for ScreenAlertController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScreenAlertController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{AlertCmd, AlertStyle};
    use crate::win_native::monitor::{all_monitor_rects, ScreenRect};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject,
        GdiFlush, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextAlign, SetTextColor, TextOutW,
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
        FF_DONTCARE, HDC, LOGFONTW, OUT_TT_PRECIS, TA_BASELINE, TA_CENTER, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetWindowLongW,
        IsIconic, IsWindow, IsWindowVisible, LoadCursorW, PeekMessageW, RegisterClassW,
        SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, GWL_EXSTYLE,
        HWND_TOPMOST, IDC_ARROW, MSG, PM_REMOVE, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_DISPLAYCHANGE,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    const WATERMARK_ANGLE_TENTHS: i32 = 220; // 22.0° counterclockwise (bottom-left -> top-right)

    fn adaptive_thickness(mon: ScreenRect) -> i32 {
        let min_dim = mon.width.min(mon.height);
        let scaled = (min_dim / 135).clamp(6, 12);
        scaled.min((min_dim / 4).max(2))
    }

    static DISPLAY_CHANGED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_DISPLAYCHANGE {
            DISPLAY_CHANGED.store(true, Ordering::Relaxed);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct LayerWin {
        hwnd: HWND,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }

    struct MonitorGroup {
        rect: ScreenRect,
        thickness: i32,
        highlight_len: i32,
        border_indices: Option<([usize; 4], [usize; 4])>, // (base, highlight)
        watermark_indices: Vec<usize>,
        active_edge: Option<usize>,
    }

    struct AlertState {
        class_name: Vec<u16>,
        hinstance: HINSTANCE,
        windows: Vec<LayerWin>,
        groups: Vec<MonitorGroup>,
        visible: bool,
        style: AlertStyle,
        phase: f64,
        zorder_counter: u32,
        main_hwnd: Arc<AtomicIsize>,
    }

    impl AlertState {
        fn new(main_hwnd: Arc<AtomicIsize>) -> Option<Self> {
            unsafe {
                let hmod = GetModuleHandleW(None).ok()?;
                let hinstance: HINSTANCE = hmod.into();
                let class_name = wide("EnvGuardTauriScreenAlert");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinstance,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
                Some(Self {
                    class_name,
                    hinstance,
                    windows: Vec::new(),
                    groups: Vec::new(),
                    visible: false,
                    style: AlertStyle::default(),
                    phase: 0.0,
                    zorder_counter: 0,
                    main_hwnd,
                })
            }
        }

        /// Keep overlays in the TOPMOST band above all third-party windows while staying strictly
        /// behind EnvGuard's own visible, non-minimized topmost window (Dashboard / Flyout / Settings)
        /// so the watermark never obscures EnvGuard's own controls or warnings.
        fn overlay_insert_after(&self) -> HWND {
            let raw = self.main_hwnd.load(Ordering::SeqCst);
            if raw != 0 {
                let main = HWND(raw as *mut c_void);
                unsafe {
                    if IsWindow(main).as_bool()
                        && IsWindowVisible(main).as_bool()
                        && !IsIconic(main).as_bool()
                    {
                        let ex_style = GetWindowLongW(main, GWL_EXSTYLE) as u32;
                        if (ex_style & WS_EX_TOPMOST.0) != 0 {
                            return main;
                        }
                    }
                }
            }
            HWND_TOPMOST
        }

        /// Atomically place an overlay window into the TOPMOST band immediately beneath EnvGuard's
        /// visible topmost window (or at `HWND_TOPMOST`), guarding against cross-thread TOCTOU
        /// demotion if `main_hwnd` loses `WS_EX_TOPMOST` concurrently.
        fn place_overlay_zorder(
            &self,
            hwnd: HWND,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            flags: SET_WINDOW_POS_FLAGS,
        ) {
            let insert_after = self.overlay_insert_after();
            unsafe {
                if insert_after != HWND_TOPMOST {
                    // Win32 SetWindowPos(non_topmost, topmost_hwnd) does NOT promote a non-topmost
                    // window back to WS_EX_TOPMOST; self-heal to HWND_TOPMOST first if needed.
                    let cur_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    if (cur_ex & WS_EX_TOPMOST.0) == 0 {
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                let ok = SetWindowPos(hwnd, insert_after, x, y, w, h, flags).is_ok();
                let still_topmost =
                    (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
                if !ok || !still_topmost {
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
                }
            }
        }

        fn ensure_windows(&mut self, count: usize) {
            unsafe {
                let ex_style = WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE;
                while self.windows.len() < count {
                    if let Ok(hwnd) = CreateWindowExW(
                        ex_style,
                        PCWSTR(self.class_name.as_ptr()),
                        PCWSTR::null(),
                        WS_POPUP,
                        0,
                        0,
                        1,
                        1,
                        None,
                        None,
                        self.hinstance,
                        None,
                    ) {
                        self.windows.push(LayerWin {
                            hwnd,
                            x: 0,
                            y: 0,
                            w: 1,
                            h: 1,
                        });
                    } else {
                        break;
                    }
                }
            }
        }

        fn rebuild_layout(&mut self) {
            let monitors = all_monitor_rects();
            let border_per_mon = if self.style.border_enabled { 8 } else { 0 };

            // Precompute watermark grid per monitor so we know exact window pool count
            let wm_plans: Vec<WatermarkPlan> = monitors
                .iter()
                .map(|&mon| {
                    if self.style.watermark_enabled {
                        plan_watermark_grid(mon, &self.style)
                    } else {
                        WatermarkPlan::empty()
                    }
                })
                .collect();

            let needed: usize = wm_plans
                .iter()
                .map(|p| border_per_mon + p.positions.len())
                .sum();
            self.ensure_windows(needed);
            self.groups.clear();

            // Hide surplus windows first
            for win in self.windows.iter().skip(needed) {
                unsafe {
                    let _ = ShowWindow(win.hwnd, SW_HIDE);
                }
            }

            let mut cursor = 0usize;
            for (mon, wm_plan) in monitors.into_iter().zip(wm_plans) {
                let thickness = adaptive_thickness(mon);
                let hl_len = (mon.width.min(mon.height) / 6).clamp(64, 220);

                // 1. Watermark tiles first so border windows sit naturally above them
                let mut watermark_indices = Vec::with_capacity(wm_plan.positions.len());
                if !wm_plan.positions.is_empty() && cursor + wm_plan.positions.len() <= self.windows.len()
                {
                    let stamp_pixels = make_watermark_bitmap(
                        wm_plan.tile_w,
                        wm_plan.tile_h,
                        &self.style.watermark_text,
                        self.style.watermark_subtext.as_deref(),
                        self.style.watermark_opacity,
                        wm_plan.main_font_px,
                        wm_plan.sub_font_px,
                    );
                    for (tx, ty) in wm_plan.positions {
                        let idx = cursor;
                        cursor += 1;
                        watermark_indices.push(idx);
                        let hwnd = self.windows[idx].hwnd;
                        self.place_overlay_zorder(
                            hwnd,
                            tx,
                            ty,
                            wm_plan.tile_w,
                            wm_plan.tile_h,
                            SWP_NOACTIVATE,
                        );
                        self.update_layer(idx, tx, ty, wm_plan.tile_w, wm_plan.tile_h, &stamp_pixels);
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                        self.place_overlay_zorder(
                            hwnd,
                            tx,
                            ty,
                            wm_plan.tile_w,
                            wm_plan.tile_h,
                            SWP_NOACTIVATE,
                        );
                    }
                }

                // 2. Flowing red perimeter border
                let border_indices = if self.style.border_enabled && cursor + 8 <= self.windows.len()
                {
                    let base_specs = [
                        // 0: top
                        (mon.x, mon.y, mon.width, thickness, 0usize),
                        // 1: right
                        (
                            mon.right() - thickness,
                            mon.y + thickness,
                            thickness,
                            (mon.height - 2 * thickness).max(1),
                            1usize,
                        ),
                        // 2: bottom
                        (
                            mon.x,
                            mon.bottom() - thickness,
                            mon.width,
                            thickness,
                            2usize,
                        ),
                        // 3: left
                        (
                            mon.x,
                            mon.y + thickness,
                            thickness,
                            (mon.height - 2 * thickness).max(1),
                            3usize,
                        ),
                    ];

                    let mut base_indices = [0usize; 4];
                    for (i, (x, y, w, h, edge)) in base_specs.into_iter().enumerate() {
                        let idx = cursor;
                        cursor += 1;
                        base_indices[i] = idx;
                        let pixels = make_base_bitmap(w, h, edge);
                        let hwnd = self.windows[idx].hwnd;
                        self.place_overlay_zorder(hwnd, x, y, w, h, SWP_NOACTIVATE);
                        self.update_layer(idx, x, y, w, h, &pixels);
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                        self.place_overlay_zorder(hwnd, x, y, w, h, SWP_NOACTIVATE);
                    }

                    let hl_specs = [
                        (mon.x, mon.y, hl_len, thickness, 0usize),
                        (mon.right() - thickness, mon.y, thickness, hl_len, 1usize),
                        (mon.x, mon.bottom() - thickness, hl_len, thickness, 2usize),
                        (mon.x, mon.y, thickness, hl_len, 3usize),
                    ];

                    let mut highlight_indices = [0usize; 4];
                    for (i, (x, y, w, h, edge)) in hl_specs.into_iter().enumerate() {
                        let idx = cursor;
                        cursor += 1;
                        highlight_indices[i] = idx;
                        let pixels = make_highlight_bitmap(w, h, edge);
                        let hwnd = self.windows[idx].hwnd;
                        self.place_overlay_zorder(hwnd, x, y, w, h, SWP_NOACTIVATE);
                        self.update_layer(idx, x, y, w, h, &pixels);
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }

                    Some((base_indices, highlight_indices))
                } else {
                    None
                };

                self.groups.push(MonitorGroup {
                    rect: mon,
                    thickness,
                    highlight_len: hl_len,
                    border_indices,
                    watermark_indices,
                    active_edge: None,
                });
            }

            if self.style.border_enabled {
                self.update_highlights();
            }
        }

        fn update_layer(&mut self, idx: usize, x: i32, y: i32, w: i32, h: i32, bgra: &[u8]) {
            let win = &mut self.windows[idx];
            win.x = x;
            win.y = y;
            win.w = w;
            win.h = h;
            let hwnd = win.hwnd;
            unsafe {
                let screen_dc = GetDC(HWND::default());
                let mem_dc = CreateCompatibleDC(screen_dc);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut c_void = std::ptr::null_mut();
                if let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                {
                    if !bits.is_null() && bgra.len() >= (w * h * 4) as usize {
                        std::ptr::copy_nonoverlapping(
                            bgra.as_ptr(),
                            bits as *mut u8,
                            (w * h * 4) as usize,
                        );
                    }
                    let old = SelectObject(mem_dc, hbmp);
                    let pt_dst = POINT { x, y };
                    let pt_src = POINT { x: 0, y: 0 };
                    let size = SIZE { cx: w, cy: h };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    let _ = UpdateLayeredWindow(
                        hwnd,
                        HDC::default(),
                        Some(&pt_dst),
                        Some(&size),
                        mem_dc,
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(hbmp);
                }
                let _ = DeleteDC(mem_dc);
                ReleaseDC(HWND::default(), screen_dc);
            }
        }

        fn reassert_watermarks_topmost(&self) {
            for g in &self.groups {
                for &wm_idx in &g.watermark_indices {
                    let wm = &self.windows[wm_idx];
                    self.place_overlay_zorder(wm.hwnd, wm.x, wm.y, wm.w, wm.h, SWP_NOACTIVATE);
                }
            }
        }

        fn update_highlights(&mut self) {
            if !self.visible {
                return;
            }
            // Periodically reassert watermarks before borders so borders stay above watermarks
            if self.zorder_counter.is_multiple_of(60) {
                self.reassert_watermarks_topmost();
            }

            let group_count = self.groups.len();
            for gi in 0..group_count {
                let (base_indices, highlight_indices, mon, thickness, highlight_len, prev_edge) = {
                    let g = &self.groups[gi];
                    let Some((base_indices, highlight_indices)) = g.border_indices else {
                        continue;
                    };
                    (
                        base_indices,
                        highlight_indices,
                        g.rect,
                        g.thickness,
                        g.highlight_len,
                        g.active_edge,
                    )
                };
                let mw = mon.width as f64;
                let mh = mon.height as f64;
                let perimeter = 2.0 * (mw + mh);
                if perimeter <= 1.0 {
                    continue;
                }
                let dist = (self.phase % 1.0) * perimeter;
                let (edge, nx, ny) = if dist < mw {
                    let x = mon.x + (dist as i32) - highlight_len / 2;
                    (0usize, x.clamp(mon.x, mon.right() - highlight_len), mon.y)
                } else if dist < mw + mh {
                    let d = (dist - mw) as i32;
                    let y = mon.y + d - highlight_len / 2;
                    (
                        1usize,
                        mon.right() - thickness,
                        y.clamp(mon.y, mon.bottom() - highlight_len),
                    )
                } else if dist < 2.0 * mw + mh {
                    let d = (dist - mw - mh) as i32;
                    let x = mon.right() - d - highlight_len / 2;
                    (
                        2usize,
                        x.clamp(mon.x, mon.right() - highlight_len),
                        mon.bottom() - thickness,
                    )
                } else {
                    let d = (dist - 2.0 * mw - mh) as i32;
                    let y = mon.bottom() - d - highlight_len / 2;
                    (
                        3usize,
                        mon.x,
                        y.clamp(mon.y, mon.bottom() - highlight_len),
                    )
                };

                if prev_edge != Some(edge) {
                    if let Some(prev) = prev_edge {
                        let prev_hwnd = self.windows[highlight_indices[prev]].hwnd;
                        unsafe {
                            let _ = ShowWindow(prev_hwnd, SW_HIDE);
                        }
                    }
                    self.groups[gi].active_edge = Some(edge);
                    let cur_hwnd = self.windows[highlight_indices[edge]].hwnd;
                    unsafe {
                        let _ = ShowWindow(cur_hwnd, SW_SHOWNOACTIVATE);
                    }
                }

                let hl_hwnd = self.windows[highlight_indices[edge]].hwnd;
                self.place_overlay_zorder(hl_hwnd, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);

                // Periodically reassert TOPMOST on all 4 base border edges so Windows taskbar
                // does not cover the bottom border after user clicks on the taskbar/tray.
                if self.zorder_counter.is_multiple_of(15) {
                    for base_idx in base_indices {
                        let base = &self.windows[base_idx];
                        self.place_overlay_zorder(
                            base.hwnd,
                            base.x,
                            base.y,
                            base.w,
                            base.h,
                            SWP_NOACTIVATE,
                        );
                    }
                    self.place_overlay_zorder(hl_hwnd, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }

        fn show(&mut self, style: AlertStyle) {
            if !style.has_any_visual() {
                self.hide();
                return;
            }
            if !self.visible || self.style != style {
                self.visible = true;
                self.style = style;
                self.zorder_counter = 0;
                self.rebuild_layout();
            }
        }

        fn hide(&mut self) {
            if !self.visible {
                return;
            }
            self.visible = false;
            for w in &self.windows {
                unsafe {
                    let _ = ShowWindow(w.hwnd, SW_HIDE);
                }
            }
            for g in &mut self.groups {
                g.active_edge = None;
            }
        }

        fn tick(&mut self) {
            if !self.visible {
                return;
            }
            if DISPLAY_CHANGED.swap(false, Ordering::Relaxed) {
                self.rebuild_layout();
                return;
            }
            self.zorder_counter = self.zorder_counter.wrapping_add(1);
            if self.style.border_enabled {
                self.phase = (self.phase + 0.0045) % 1.0;
                self.update_highlights();
            } else {
                // Watermark-only mode: low-frequency topmost maintenance
                self.reassert_watermarks_topmost();
            }
        }

        fn destroy(&mut self) {
            for w in self.windows.drain(..) {
                unsafe {
                    let _ = DestroyWindow(w.hwnd);
                }
            }
            self.groups.clear();
            self.visible = false;
        }
    }

    struct WatermarkPlan {
        tile_w: i32,
        tile_h: i32,
        main_font_px: i32,
        sub_font_px: i32,
        positions: Vec<(i32, i32)>,
    }

    impl WatermarkPlan {
        fn empty() -> Self {
            Self {
                tile_w: 0,
                tile_h: 0,
                main_font_px: 0,
                sub_font_px: 0,
                positions: Vec::new(),
            }
        }
    }

    fn plan_watermark_grid(mon: ScreenRect, style: &AlertStyle) -> WatermarkPlan {
        let scale = (mon.height as f64 / 1080.0).clamp(0.85, 1.85);
        let main_font_px = (42.0 * scale).round() as i32;
        let sub_font_px = (15.0 * scale).round() as i32;
        let has_sub = style
            .watermark_subtext
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

        let cols = ((mon.width as f64) / (560.0 * scale)).round().clamp(2.0, 5.0) as i32;
        let rows = ((mon.height as f64) / (380.0 * scale)).round().clamp(2.0, 4.0) as i32;
        let cell_w = (mon.width / cols).max(120);
        let cell_h = (mon.height / rows).max(100);

        let desired_w = (340.0 * scale).round() as i32;
        let desired_h = if has_sub {
            (205.0 * scale).round() as i32
        } else {
            (175.0 * scale).round() as i32
        };
        let tile_w = desired_w.min((cell_w - 16).max(120));
        let tile_h = desired_h.min((cell_h - 16).max(100));

        let mut positions = Vec::with_capacity((cols * rows) as usize);
        for r in 0..rows {
            for c in 0..cols {
                let x = mon.x + c * cell_w + (cell_w - tile_w) / 2;
                let y = mon.y + r * cell_h + (cell_h - tile_h) / 2;
                positions.push((x, y));
            }
        }

        WatermarkPlan {
            tile_w,
            tile_h,
            main_font_px,
            sub_font_px,
            positions,
        }
    }

    fn premultiply_bgra(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
        let af = a as u16;
        [
            ((b as u16 * af) / 255) as u8,
            ((g as u16 * af) / 255) as u8,
            ((r as u16 * af) / 255) as u8,
            a,
        ]
    }

    fn build_rotated_font(font_px: i32, weight: i32, face: &str) -> LOGFONTW {
        let mut lf = LOGFONTW {
            lfHeight: -font_px,
            lfEscapement: WATERMARK_ANGLE_TENTHS,
            lfOrientation: WATERMARK_ANGLE_TENTHS,
            lfWeight: weight,
            lfCharSet: DEFAULT_CHARSET,
            lfOutPrecision: OUT_TT_PRECIS,
            lfClipPrecision: CLIP_DEFAULT_PRECIS,
            lfQuality: ANTIALIASED_QUALITY,
            lfPitchAndFamily: DEFAULT_PITCH.0 | FF_DONTCARE.0,
            ..Default::default()
        };
        for (slot, ch) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
            *slot = ch;
        }
        lf
    }

    fn truncate_chars(text: &str, max_chars: usize) -> String {
        if text.chars().count() <= max_chars {
            text.to_string()
        } else {
            let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
            format!("{}…", cut)
        }
    }

    /// Render a single crisp antialiased diagonal watermark stamp into a premultiplied BGRA buffer.
    /// Uses grayscale GDI text on a black DIB and converts luminance into alpha to avoid
    /// ClearType color fringing while preserving full alpha transparency over light & dark apps.
    fn make_watermark_bitmap(
        w: i32,
        h: i32,
        main_text: &str,
        subtext: Option<&str>,
        opacity_pct: u8,
        main_font_px: i32,
        sub_font_px: i32,
    ) -> Vec<u8> {
        let byte_len = (w * h * 4) as usize;
        let mut out = vec![0u8; byte_len];
        if w <= 0 || h <= 0 {
            return out;
        }

        let main_utf16: Vec<u16> = main_text.encode_utf16().collect();
        let sub_utf16: Option<Vec<u16>> = subtext
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "—")
            .map(|s| truncate_chars(s, 28).encode_utf16().collect());

        let max_alpha = ((opacity_pct.clamp(5, 40) as u32 * 255) / 100) as u8;
        // Soft coral-crimson matching classic production watermarks on light tables and dark IDEs
        const TINT_R: u32 = 235;
        const TINT_G: u32 = 45;
        const TINT_B: u32 = 65;

        unsafe {
            let screen_dc = GetDC(HWND::default());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            if let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                if !bits.is_null() {
                    // Clear to pure black (0 coverage)
                    std::ptr::write_bytes(bits as *mut u8, 0, byte_len);
                    let old_bmp = SelectObject(mem_dc, hbmp);
                    let _ = SetBkMode(mem_dc, TRANSPARENT);
                    let _ = SetTextAlign(mem_dc, TA_CENTER | TA_BASELINE);

                    let theta = (WATERMARK_ANGLE_TENTHS as f64 / 10.0).to_radians();
                    // Unit normal pointing perpendicular downward from the tilted baseline
                    let nx = theta.sin();
                    let ny = theta.cos();
                    let cx = w as f64 / 2.0;
                    let cy = h as f64 / 2.0;

                    let main_offset = if sub_utf16.is_some() {
                        0.12 * main_font_px as f64
                    } else {
                        0.34 * main_font_px as f64
                    };

                    let lf_main = build_rotated_font(main_font_px, 600, "Microsoft YaHei UI");
                    let hfont_main = CreateFontIndirectW(&lf_main);
                    let old_font = SelectObject(mem_dc, hfont_main);
                    let _ = SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
                    let mx = (cx + nx * main_offset).round() as i32;
                    let my = (cy + ny * main_offset).round() as i32;
                    let _ = TextOutW(mem_dc, mx, my, &main_utf16);
                    SelectObject(mem_dc, old_font);
                    let _ = DeleteObject(hfont_main);

                    if let Some(ref sub) = sub_utf16 {
                        let sub_offset = main_offset + (sub_font_px as f64) * 1.35 + 4.0;
                        let lf_sub = build_rotated_font(sub_font_px, 500, "Cascadia Code");
                        let hfont_sub = CreateFontIndirectW(&lf_sub);
                        let old_sub = SelectObject(mem_dc, hfont_sub);
                        // Slightly softer coverage (~78%) so primary label stays visually dominant
                        let _ = SetTextColor(mem_dc, COLORREF(0x00C8_C8C8));
                        let sx = (cx + nx * sub_offset).round() as i32;
                        let sy = (cy + ny * sub_offset).round() as i32;
                        let _ = TextOutW(mem_dc, sx, sy, sub);
                        SelectObject(mem_dc, old_sub);
                        let _ = DeleteObject(hfont_sub);
                    }

                    let _ = GdiFlush();

                    let src = std::slice::from_raw_parts(bits as *const u8, byte_len);
                    for (dst_px, src_px) in out
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src.as_chunks::<4>().0)
                    {
                        // Antialiased grayscale text yields R == G == B == coverage (0..255)
                        let coverage = src_px[2] as u32;
                        if coverage == 0 {
                            continue;
                        }
                        let a = (coverage * max_alpha as u32 + 127) / 255;
                        if a == 0 {
                            continue;
                        }
                        dst_px[0] = ((TINT_B * a + 127) / 255) as u8;
                        dst_px[1] = ((TINT_G * a + 127) / 255) as u8;
                        dst_px[2] = ((TINT_R * a + 127) / 255) as u8;
                        dst_px[3] = a as u8;
                    }

                    SelectObject(mem_dc, old_bmp);
                }
                let _ = DeleteObject(hbmp);
            }
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
        }

        out
    }

    /// Vivid solid red frame with crisp bright-white inner and outer hairline accents.
    fn make_base_bitmap(w: i32, h: i32, edge: usize) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let body = premultiply_bgra(255, 23, 68, 245);
        let accent = premultiply_bgra(255, 220, 220, 255);
        let horizontal = edge == 0 || edge == 2;
        for y in 0..h {
            for x in 0..w {
                let is_accent = if horizontal {
                    y == 0 || y == h - 1
                } else {
                    x == 0 || x == w - 1
                };
                let px = if is_accent { accent } else { body };
                let off = ((y * w + x) * 4) as usize;
                buf[off..off + 4].copy_from_slice(&px);
            }
        }
        buf
    }

    /// Smooth cosine-bell glowing white-pink light streak along the moving axis.
    fn make_highlight_bitmap(w: i32, h: i32, edge: usize) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let horizontal = edge == 0 || edge == 2;
        let len = if horizontal { w } else { h }.max(1) as f64;
        for y in 0..h {
            for x in 0..w {
                let pos = if horizontal { x } else { y } as f64;
                let t = (pos + 0.5) / len;
                let intensity = (std::f64::consts::PI * t).sin().powf(1.8);
                let alpha = (intensity * 245.0).clamp(0.0, 255.0) as u8;
                let r = 255u8;
                let g = (110.0 + 135.0 * intensity).clamp(0.0, 255.0) as u8;
                let b = (110.0 + 135.0 * intensity).clamp(0.0, 255.0) as u8;
                let px = premultiply_bgra(r, g, b, alpha);
                let off = ((y * w + x) * 4) as usize;
                buf[off..off + 4].copy_from_slice(&px);
            }
        }
        buf
    }

    pub fn run_alert_thread(
        rx: mpsc::Receiver<AlertCmd>,
        active: Arc<AtomicBool>,
        main_hwnd: Arc<AtomicIsize>,
    ) {
        let Some(mut state) = AlertState::new(main_hwnd) else {
            return;
        };
        let border_interval = Duration::from_millis(33);
        let static_interval = Duration::from_millis(1200);
        let mut last_tick = Instant::now();

        loop {
            // Drain Win32 messages (including WM_DISPLAYCHANGE)
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            // Drain incoming control commands and coalesce burst Show/Hide updates
            // so rapid watermark opacity dragging only redraws the latest style.
            let mut pending_cmd: Option<AlertCmd> = None;
            loop {
                match rx.try_recv() {
                    Ok(AlertCmd::Shutdown) => {
                        state.destroy();
                        active.store(false, Ordering::Relaxed);
                        return;
                    }
                    Ok(cmd) => {
                        pending_cmd = Some(cmd);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        state.destroy();
                        active.store(false, Ordering::Relaxed);
                        return;
                    }
                }
            }
            if let Some(cmd) = pending_cmd {
                match cmd {
                    AlertCmd::Show(style) => {
                        state.show(style);
                        active.store(state.visible, Ordering::Relaxed);
                        last_tick = Instant::now();
                    }
                    AlertCmd::Hide => {
                        state.hide();
                        active.store(false, Ordering::Relaxed);
                    }
                    AlertCmd::Shutdown => unreachable!(),
                }
            }

            if state.visible {
                let tick_interval = if state.style.border_enabled {
                    border_interval
                } else {
                    static_interval
                };
                let elapsed = last_tick.elapsed();
                if elapsed >= tick_interval {
                    state.tick();
                    last_tick = Instant::now();
                } else {
                    // Cap sleep at 200ms in static mode so WM_DISPLAYCHANGE stays responsive
                    let wait = tick_interval
                        .saturating_sub(elapsed)
                        .min(Duration::from_millis(200));
                    match rx.recv_timeout(wait) {
                        Ok(first_cmd) => {
                            let mut latest = first_cmd;
                            if matches!(latest, AlertCmd::Shutdown) {
                                state.destroy();
                                active.store(false, Ordering::Relaxed);
                                return;
                            }
                            while let Ok(next_cmd) = rx.try_recv() {
                                if matches!(next_cmd, AlertCmd::Shutdown) {
                                    state.destroy();
                                    active.store(false, Ordering::Relaxed);
                                    return;
                                }
                                latest = next_cmd;
                            }
                            match latest {
                                AlertCmd::Show(style) => {
                                    state.show(style);
                                    active.store(state.visible, Ordering::Relaxed);
                                    last_tick = Instant::now();
                                }
                                AlertCmd::Hide => {
                                    state.hide();
                                    active.store(false, Ordering::Relaxed);
                                }
                                AlertCmd::Shutdown => unreachable!(),
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            state.destroy();
                            active.store(false, Ordering::Relaxed);
                            return;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            } else {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(first_cmd) => {
                        let mut latest = first_cmd;
                        if matches!(latest, AlertCmd::Shutdown) {
                            state.destroy();
                            active.store(false, Ordering::Relaxed);
                            return;
                        }
                        while let Ok(next_cmd) = rx.try_recv() {
                            if matches!(next_cmd, AlertCmd::Shutdown) {
                                state.destroy();
                                active.store(false, Ordering::Relaxed);
                                return;
                            }
                            latest = next_cmd;
                        }
                        match latest {
                            AlertCmd::Show(style) => {
                                state.show(style);
                                active.store(state.visible, Ordering::Relaxed);
                                last_tick = Instant::now();
                            }
                            AlertCmd::Hide => {
                                state.hide();
                                active.store(false, Ordering::Relaxed);
                            }
                            AlertCmd::Shutdown => unreachable!(),
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        state.destroy();
                        active.store(false, Ordering::Relaxed);
                        return;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn test_plan_watermark_grid_scales_cleanly() {
            let mon_1080p = ScreenRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            };
            let style = AlertStyle::default();
            let plan = plan_watermark_grid(mon_1080p, &style);
            assert!(plan.positions.len() >= 6 && plan.positions.len() <= 12);
            assert!(plan.tile_w >= 200 && plan.tile_h >= 120);
            for (x, y) in plan.positions {
                assert!(x >= 0 && x + plan.tile_w <= mon_1080p.width);
                assert!(y >= 0 && y + plan.tile_h <= mon_1080p.height);
            }
        }

        #[test]
        fn test_make_watermark_bitmap_renders_non_empty_antialiased_alpha() {
            let bmp = make_watermark_bitmap(320, 180, "生产环境", Some("app_prod"), 15, 40, 15);
            assert_eq!(bmp.len(), 320 * 180 * 4);
            let non_zero_alpha = bmp.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
            assert!(non_zero_alpha > 200, "watermark should render visible text pixels");
            // Every pixel must respect premultiplied BGRA invariant (channel <= alpha)
            for px in bmp.as_chunks::<4>().0 {
                assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            }
        }
    }
}
