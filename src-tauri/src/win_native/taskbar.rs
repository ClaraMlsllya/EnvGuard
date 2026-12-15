//! Native Windows taskbar status pill (`WS_CHILD | WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY`)
//! mounted on the primary horizontal taskbar (`Shell_TrayWnd`), coordinated by a dedicated
//! hidden top-level message host (`host_hwnd`) on its own worker thread (`envguard-taskbar-pill`).
//!
//! Zero WebView2 overhead (< 2 MB RAM, ~0% idle CPU), Per-Monitor DPI aware, adaptive to
//! Windows light/dark taskbar theme (`SystemUsesLightTheme`), with Explorer restart recovery
//! (`TaskbarCreated`), runtime process integrity-level safety fallback, and non-blocking event
//! dispatch over an unbounded async channel.

use crate::evaluator::EnvLevel;
use crate::win_native::monitor::ScreenRect;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskbarPillState {
    pub mode: String, // "taskbar" | "orb" | "none"
    pub level: EnvLevel,
    pub db_display: String,
    pub position: String, // "right" | "left"
    pub density: String,  // "standard" | "compact"
    pub offset_x: i32,    // logical px (-600..=600)
    pub orb_x: Option<i32>,
    pub orb_y: Option<i32>,
    pub has_risk: bool,
    pub alert_muted: bool,
    pub dashboard_visible: bool,
}

impl Default for TaskbarPillState {
    fn default() -> Self {
        Self {
            mode: "taskbar".to_string(),
            level: EnvLevel::Unknown,
            db_display: "—".to_string(),
            position: "right".to_string(),
            density: "standard".to_string(),
            offset_x: 0,
            orb_x: None,
            orb_y: None,
            has_risk: false,
            alert_muted: false,
            dashboard_visible: true,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TaskbarEvent {
    LeftClick(ScreenRect),
    OpenDashboard,
    OrbMoved(i32, i32),
    MenuAction(&'static str),
    TrayMetricsChanged,
    SystemThemeChanged(bool),
}

/// Returns `true` when Windows apps are configured to use Dark Mode
/// (`HKCU\...\Themes\Personalize\AppsUseLightTheme == 0`).
/// Defaults to `false` (Light Mode) if the registry value is absent.
pub fn is_windows_app_dark_theme() -> bool {
    #[cfg(windows)]
    {
        win_impl::is_windows_app_dark_theme()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns the exact physical pixel dimension Windows expects for system tray icons
/// (`SM_CXSMICON` at the taskbar monitor's DPI, e.g. 16@100%, 20@125%, 24@150%, 32@200%).
pub fn tray_icon_physical_size() -> u32 {
    #[cfg(windows)]
    {
        win_impl::tray_icon_physical_size()
    }
    #[cfg(not(windows))]
    {
        32
    }
}

#[derive(Debug, Clone)]
enum TaskbarCmd {
    Update(TaskbarPillState),
    HideTemporarily,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Pure geometry calculator for the taskbar pill in `Shell_TrayWnd` client coordinates.
/// Returns `None` for vertical or degenerate taskbars (`tray_h >= tray_w` or too small).
#[allow(clippy::too_many_arguments)]
pub fn compute_taskbar_pill_rect(
    tray_w: i32,
    tray_h: i32,
    notify_left_client: Option<i32>,
    dpi: u32,
    position: &str,
    density: &str,
    offset_x_logical: i32,
    db_display_chars: usize,
) -> Option<ClientRect> {
    if tray_w < 160 || tray_h < 24 || tray_h >= tray_w {
        return None;
    }
    let scale = (dpi.max(72) as f64) / 96.0;
    let sc = |v: f64| -> i32 { (v * scale).round() as i32 };

    let pill_h = (tray_h - sc(10.0)).clamp(sc(26.0), sc(38.0)).min(tray_h);
    let pill_w = if density == "compact" {
        sc(70.0)
    } else {
        // Scale width smoothly with DB name length within [108dp, 164dp]
        let extra_chars = db_display_chars.saturating_sub(8).min(10) as f64;
        sc(108.0 + extra_chars * 5.6).clamp(sc(108.0), sc(164.0))
    }
    .min((tray_w - sc(8.0)).max(sc(56.0)));

    let margin = sc(4.0);
    let gap = sc(8.0);
    let offset_px = sc(offset_x_logical.clamp(-600, 600) as f64);

    let raw_x = if position == "left" {
        sc(10.0) + offset_px
    } else {
        let right_edge = notify_left_client
            .filter(|&l| l > pill_w + margin && l <= tray_w)
            .unwrap_or_else(|| (tray_w - sc(210.0)).max(pill_w + gap + margin));
        right_edge - gap - pill_w + offset_px
    };

    let max_x = (tray_w - pill_w - margin).max(margin);
    let x = raw_x.clamp(margin, max_x);
    let y = ((tray_h - pill_h) / 2).max(0);

    Some(ClientRect {
        x,
        y,
        width: pill_w,
        height: pill_h,
    })
}

struct RuntimeHandle {
    tx: mpsc::Sender<TaskbarCmd>,
    host_hwnd: Arc<AtomicIsize>,
    exited: Arc<(Mutex<bool>, Condvar)>,
}

pub struct TaskbarController {
    stopped: Arc<AtomicBool>,
    runtime: Mutex<Option<RuntimeHandle>>,
    consumer: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl TaskbarController {
    pub fn new() -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            runtime: Mutex::new(None),
            consumer: Mutex::new(None),
        }
    }

    pub fn stopped_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stopped)
    }

    pub fn set_consumer_handle(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        let mut g = self.consumer.lock().unwrap();
        if let Some(prev) = g.replace(handle) {
            prev.abort();
        }
    }

    pub fn start(&self, event_tx: UnboundedSender<TaskbarEvent>, initial: TaskbarPillState) {
        let mut guard = self.runtime.lock().unwrap();
        if guard.is_some() || self.stopped.load(Ordering::SeqCst) {
            return;
        }

        let (tx, rx) = mpsc::channel::<TaskbarCmd>();
        let host_hwnd = Arc::new(AtomicIsize::new(0));
        let exited = Arc::new((Mutex::new(false), Condvar::new()));
        let stopped = Arc::clone(&self.stopped);

        let _ = tx.send(TaskbarCmd::Update(initial));

        let host_clone = Arc::clone(&host_hwnd);
        let exited_clone = Arc::clone(&exited);
        #[cfg(target_os = "windows")]
        let spawned = std::thread::Builder::new()
            .name("envguard-taskbar-pill".into())
            .spawn(move || {
                win_impl::run_taskbar_thread(rx, event_tx, stopped, host_clone, exited_clone);
            })
            .is_ok();

        #[cfg(not(target_os = "windows"))]
        let spawned = {
            let _ = (rx, event_tx, stopped, host_clone);
            let (lock, cvar) = &*exited_clone;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
            true
        };

        if spawned {
            *guard = Some(RuntimeHandle {
                tx,
                host_hwnd,
                exited,
            });
        }
    }

    pub fn update(&self, state: TaskbarPillState) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let guard = self.runtime.lock().unwrap();
        if let Some(ref rt) = *guard {
            let _ = rt.tx.send(TaskbarCmd::Update(state));
            wake_host(rt.host_hwnd.load(Ordering::SeqCst));
        }
    }

    pub fn hide_temporarily(&self) {
        let guard = self.runtime.lock().unwrap();
        if let Some(ref rt) = *guard {
            let _ = rt.tx.send(TaskbarCmd::HideTemporarily);
            wake_host(rt.host_hwnd.load(Ordering::SeqCst));
        }
    }

    /// Graceful non-hanging shutdown: stops event dispatch, aborts consumer task, signals the
    /// taskbar thread to cancel any open modal menu and destroy windows, and waits up to 250ms
    /// (detaching cleanly if Explorer is currently hung).
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(handle) = self.consumer.lock().unwrap().take() {
            handle.abort();
        }
        let rt_opt = self.runtime.lock().unwrap().take();
        if let Some(rt) = rt_opt {
            let _ = rt.tx.send(TaskbarCmd::Shutdown);
            wake_host(rt.host_hwnd.load(Ordering::SeqCst));
            let (lock, cvar) = &*rt.exited;
            let done = lock.lock().unwrap();
            if !*done {
                let _ = cvar.wait_timeout_while(done, Duration::from_millis(250), |d| !*d);
            }
        }
    }
}

impl Default for TaskbarController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TaskbarController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
fn wake_host(raw: isize) {
    if raw != 0 {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        unsafe {
            let _ = PostMessageW(
                HWND(raw as *mut core::ffi::c_void),
                win_impl::WM_APP_CMD,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn wake_host(_raw: isize) {}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{compute_taskbar_pill_rect, ClientRect, TaskbarCmd, TaskbarEvent, TaskbarPillState};
    use crate::evaluator::EnvLevel;
    use crate::tray::{MENU_OPEN_BACKUPS, MENU_QUICK_DEV, MENU_QUIT, MENU_SHOW_MAIN, MENU_TOGGLE_ALERT};
    use crate::win_native::monitor::{
        clamp_panel_in_rect, monitor_dpi_for_point, monitor_work_area_for_point, ScreenRect,
    };
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{mpsc, Arc, Condvar, Mutex};
    use tokio::sync::mpsc::UnboundedSender;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, SetLastError, COLORREF, ERROR_SUCCESS, HANDLE, HINSTANCE, HWND,
        LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject,
        GdiFlush, GetDC, MapWindowPoints, ReleaseDC, SelectObject, SetBkMode, SetTextAlign,
        SetTextColor, TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
        DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE, HDC, LOGFONTW, OUT_TT_PRECIS, TA_CENTER,
        TA_LEFT, TA_TOP, TRANSPARENT,
    };
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, EndMenu, FindWindowExW, FindWindowW, GetClientRect, GetCursorPos,
        GetMessageW, GetSystemMetrics, GetWindow, GetWindowRect, GetWindowThreadProcessId,
        IsWindow, IsWindowVisible, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowPos,
        ShowWindow, TrackPopupMenuEx, TranslateMessage, UpdateLayeredWindow, CS_DBLCLKS,
        GW_HWNDPREV, HWND_TOP, HWND_TOPMOST, IDC_HAND, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
        SM_CXSMICON, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
        TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, ULW_ALPHA, WM_APP, WM_CAPTURECHANGED,
        WM_DISPLAYCHANGE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL,
        WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        WS_VISIBLE,
    };

    const WM_MOUSELEAVE: u32 = 0x02A3;

    const ORB_CANVAS_DP: f64 = 68.0;

    fn orb_canvas_px(dpi: u32) -> i32 {
        ((ORB_CANVAS_DP * (dpi.max(72) as f64) / 96.0).round() as i32).clamp(52, 152)
    }

    pub const WM_APP_CMD: u32 = WM_APP + 101;
    const TIMER_WATCH: usize = 1;
    const WATCH_INTERVAL_MS: u32 = 1000;

    const CMD_SHOW_MAIN: u32 = 1001;
    const CMD_QUICK_DEV: u32 = 1002;
    const CMD_TOGGLE_ALERT: u32 = 1003;
    const CMD_OPEN_BACKUPS: u32 = 1004;
    const CMD_QUIT: u32 = 1005;

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn process_integrity_rid(process: HANDLE) -> Option<u32> {
        unsafe {
            let mut raw_token = HANDLE::default();
            if OpenProcessToken(process, TOKEN_QUERY, &mut raw_token).is_err() {
                return None;
            }
            let token = OwnedHandle(raw_token);
            let mut needed = 0u32;
            let _ = GetTokenInformation(token.0, TokenIntegrityLevel, None, 0, &mut needed);
            if needed < size_of::<TOKEN_MANDATORY_LABEL>() as u32 || needed > 4096 {
                return None;
            }
            let words = (needed as usize).div_ceil(size_of::<usize>());
            let mut buf = vec![0usize; words];
            let cap_bytes = (words * size_of::<usize>()) as u32;
            if GetTokenInformation(
                token.0,
                TokenIntegrityLevel,
                Some(buf.as_mut_ptr() as *mut c_void),
                cap_bytes,
                &mut needed,
            )
            .is_err()
            {
                return None;
            }
            let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
            let sid = label.Label.Sid;
            if sid.is_invalid() {
                return None;
            }
            let count_ptr = GetSidSubAuthorityCount(sid);
            if count_ptr.is_null() {
                return None;
            }
            let count = *count_ptr as u32;
            if count == 0 {
                return None;
            }
            let rid_ptr = GetSidSubAuthority(sid, count - 1);
            if rid_ptr.is_null() {
                return None;
            }
            Some(*rid_ptr)
        }
    }

    fn check_same_integrity_as_window(target_hwnd: HWND) -> bool {
        unsafe {
            let Some(our_rid) = process_integrity_rid(GetCurrentProcess()) else {
                return false;
            };
            let mut target_pid = 0u32;
            let _ = GetWindowThreadProcessId(target_hwnd, Some(&mut target_pid));
            if target_pid == 0 {
                return false;
            }
            let Ok(raw_proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, target_pid)
            else {
                return false;
            };
            let proc_handle = OwnedHandle(raw_proc);
            let Some(their_rid) = process_integrity_rid(proc_handle.0) else {
                return false;
            };
            our_rid == their_rid
        }
    }

    pub(super) fn tray_icon_physical_size() -> u32 {
        unsafe {
            let tray = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
            let dpi = if !tray.0.is_null() {
                let d = GetDpiForWindow(tray);
                if d >= 72 {
                    d
                } else {
                    96
                }
            } else {
                96
            };
            let sm = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
            let px = if sm > 0 {
                sm
            } else {
                GetSystemMetrics(SM_CXSMICON)
            };
            px.clamp(16, 64) as u32
        }
    }

    pub(super) fn is_windows_app_dark_theme() -> bool {
        unsafe {
            let mut value = 1u32;
            let mut size = size_of::<u32>() as u32;
            let status = RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut c_void),
                Some(&mut size),
            );
            status.is_ok() && value == 0
        }
    }

    fn is_taskbar_light_theme() -> bool {
        unsafe {
            let mut value = 0u32;
            let mut size = size_of::<u32>() as u32;
            let status = RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("SystemUsesLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut c_void),
                Some(&mut size),
            );
            status.is_ok() && value != 0
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RenderSig {
        w: i32,
        h: i32,
        dpi: u32,
        light: bool,
        hovered: bool,
        level: EnvLevel,
        db_display: String,
        density: String,
        has_risk: bool,
    }

    struct MenuSnapshot {
        status_line: String,
        dashboard_visible: bool,
        is_prod: bool,
        alert_muted: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct OrbRenderSig {
        size: i32,
        dpi: u32,
        hovered: bool,
        level: EnvLevel,
        has_risk: bool,
    }

    struct ThreadState {
        hinstance: HINSTANCE,
        pill_class: Vec<u16>,
        orb_class: Vec<u16>,
        host_hwnd: HWND,
        tray_hwnd: HWND,
        pill_hwnd: HWND,
        orb_hwnd: HWND,
        last_checked_tray: isize,
        last_integrity_ok: bool,
        timer_active: bool,
        hovered: bool,
        orb_hovered: bool,
        orb_pos: Option<(i32, i32)>,
        orb_size: i32,
        orb_pointer_down: bool,
        orb_dragging: bool,
        orb_drag_start_cursor: (i32, i32),
        orb_drag_start_pos: (i32, i32),
        menu_open: bool,
        temporarily_hidden: bool,
        state: TaskbarPillState,
        last_rect: Option<ClientRect>,
        last_render: Option<RenderSig>,
        last_orb_render: Option<OrbRenderSig>,
        last_tray_icon_px: u32,
        last_app_dark: bool,
        rx: mpsc::Receiver<TaskbarCmd>,
        event_tx: UnboundedSender<TaskbarEvent>,
        stopped: Arc<AtomicBool>,
    }

    thread_local! {
        static TLS_STATE: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
        static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
        static DEFERRED_CMD: Cell<bool> = const { Cell::new(false) };
        static DEFERRED_SYNC: Cell<bool> = const { Cell::new(false) };
        static DEFERRED_FORCE_REDRAW: Cell<bool> = const { Cell::new(false) };
        static DEFERRED_RECREATE: Cell<bool> = const { Cell::new(false) };
    }

    fn flush_deferred_in_tls() {
        for _ in 0..8 {
            let need_cmd = DEFERRED_CMD.replace(false);
            if need_cmd && drain_commands_in_tls() {
                return;
            }
            let need_recreate = DEFERRED_RECREATE.replace(false);
            let need_force = DEFERRED_FORCE_REDRAW.replace(false);
            let need_sync = DEFERRED_SYNC.replace(false) || need_force || need_recreate;
            if !need_sync {
                if !DEFERRED_CMD.get() {
                    break;
                }
                continue;
            }
            let ran = TLS_STATE.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else {
                    DEFERRED_SYNC.set(true);
                    if need_force {
                        DEFERRED_FORCE_REDRAW.set(true);
                    }
                    if need_recreate {
                        DEFERRED_RECREATE.set(true);
                    }
                    return false;
                };
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if st.stopped.load(Ordering::SeqCst) {
                    return false;
                }
                if st.menu_open {
                    DEFERRED_SYNC.set(true);
                    if need_force {
                        DEFERRED_FORCE_REDRAW.set(true);
                    }
                    if need_recreate {
                        DEFERRED_RECREATE.set(true);
                    }
                    return false;
                }
                if need_recreate {
                    st.destroy_pill();
                    st.last_checked_tray = 0;
                }
                st.ensure_pill_and_sync(need_force || need_recreate);
                true
            });
            if !ran {
                break;
            }
        }
    }

    impl ThreadState {
        fn set_timer(&mut self, active: bool) {
            if self.host_hwnd.0.is_null() {
                return;
            }
            unsafe {
                if active && !self.timer_active {
                    let _ = SetTimer(self.host_hwnd, TIMER_WATCH, WATCH_INTERVAL_MS, None);
                    self.timer_active = true;
                } else if !active && self.timer_active {
                    let _ = KillTimer(self.host_hwnd, TIMER_WATCH);
                    self.timer_active = false;
                }
            }
        }

        fn destroy_pill(&mut self) {
            if !self.pill_hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.pill_hwnd);
                }
                self.pill_hwnd = HWND::default();
            }
            self.tray_hwnd = HWND::default();
            self.hovered = false;
            self.last_rect = None;
            self.last_render = None;
        }

        fn destroy_orb(&mut self) {
            if !self.orb_hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.orb_hwnd);
                }
                self.orb_hwnd = HWND::default();
            }
            self.orb_hovered = false;
            self.orb_pointer_down = false;
            self.orb_dragging = false;
            self.orb_size = 0;
            self.last_orb_render = None;
        }

        fn destroy_all_widgets(&mut self) {
            self.destroy_pill();
            self.destroy_orb();
        }

        fn ensure_orb_and_sync(&mut self, force_redraw: bool) {
            self.set_timer(true);
            // Never resize, reposition, or upload layered size while user is actively dragging
            if self.orb_dragging {
                return;
            }

            let initial_pos = if let Some(p) = self.orb_pos {
                p
            } else if let (Some(ox), Some(oy)) = (self.state.orb_x, self.state.orb_y) {
                (ox, oy)
            } else {
                let primary = monitor_work_area_for_point(0, 0);
                let init_dpi = monitor_dpi_for_point(primary.right() - 10, primary.bottom() - 10);
                let init_size = orb_canvas_px(init_dpi);
                (
                    primary.right() - init_size - 18,
                    primary.bottom() - init_size - 64,
                )
            };

            let sample_half = if self.orb_size > 0 {
                self.orb_size / 2
            } else {
                34
            };
            let dpi = monitor_dpi_for_point(
                initial_pos.0 + sample_half,
                initial_pos.1 + sample_half,
            );
            let size = orb_canvas_px(dpi);
            let work = monitor_work_area_for_point(initial_pos.0 + size / 2, initial_pos.1 + size / 2);
            let (cx, cy) = clamp_panel_in_rect(initial_pos.0, initial_pos.1, size, size, work);

            if self.orb_hwnd.0.is_null() || unsafe { !IsWindow(self.orb_hwnd).as_bool() } {
                self.destroy_orb();
                let created = unsafe {
                    CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        PCWSTR(self.orb_class.as_ptr()),
                        PCWSTR::null(),
                        WS_POPUP | WS_VISIBLE,
                        cx,
                        cy,
                        size,
                        size,
                        None,
                        None,
                        self.hinstance,
                        None,
                    )
                };
                match created {
                    Ok(hwnd) => {
                        self.orb_hwnd = hwnd;
                        self.orb_pos = Some((cx, cy));
                        self.orb_size = size;
                    }
                    Err(_) => return,
                }
            } else if !self.orb_dragging {
                let needs_move = self.orb_pos != Some((cx, cy)) || self.orb_size != size;
                let needs_raise = unsafe { !IsWindowVisible(self.orb_hwnd).as_bool() };
                if needs_move || needs_raise {
                    unsafe {
                        let _ = SetWindowPos(
                            self.orb_hwnd,
                            HWND_TOPMOST,
                            cx,
                            cy,
                            size,
                            size,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    self.orb_pos = Some((cx, cy));
                    self.orb_size = size;
                }
            }

            let sig = OrbRenderSig {
                size,
                dpi,
                hovered: self.orb_hovered,
                level: self.state.level,
                has_risk: self.state.has_risk,
            };
            if force_redraw || self.last_orb_render.as_ref() != Some(&sig) {
                paint_layered_orb(self.orb_hwnd, &sig);
                self.last_orb_render = Some(sig);
            }
        }

        fn ensure_pill_and_sync(&mut self, force_redraw: bool) {
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let cur_tray_px = tray_icon_physical_size();
            if cur_tray_px != self.last_tray_icon_px {
                self.last_tray_icon_px = cur_tray_px;
                self.emit_event(TaskbarEvent::TrayMetricsChanged);
            }
            let cur_app_dark = is_windows_app_dark_theme();
            if cur_app_dark != self.last_app_dark {
                self.last_app_dark = cur_app_dark;
                self.emit_event(TaskbarEvent::SystemThemeChanged(cur_app_dark));
            }
            if self.temporarily_hidden || self.state.mode == "none" {
                self.destroy_all_widgets();
                self.set_timer(false);
                return;
            }
            if self.state.mode == "orb" {
                self.destroy_pill();
                self.ensure_orb_and_sync(force_redraw);
                return;
            }

            self.destroy_orb();
            self.set_timer(true);

            let found_tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default() };
            if found_tray.0.is_null() || unsafe { !IsWindow(found_tray).as_bool() } {
                self.destroy_pill();
                return;
            }

            // Re-validate integrity level only when the taskbar HWND changes (e.g. startup or Explorer restart)
            let tray_raw = found_tray.0 as isize;
            if self.last_checked_tray != tray_raw {
                self.last_checked_tray = tray_raw;
                self.last_integrity_ok = check_same_integrity_as_window(found_tray);
            }
            if !self.last_integrity_ok {
                self.destroy_pill();
                return;
            }

            // Rebuild child window if taskbar handle changed or child disappeared
            if self.tray_hwnd != found_tray
                || self.pill_hwnd.0.is_null()
                || unsafe { !IsWindow(self.pill_hwnd).as_bool() }
            {
                self.destroy_pill();
                self.tray_hwnd = found_tray;
                let created = unsafe {
                    CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
                        PCWSTR(self.pill_class.as_ptr()),
                        PCWSTR::null(),
                        WS_CHILD | WS_VISIBLE,
                        0,
                        0,
                        1,
                        1,
                        found_tray,
                        None,
                        self.hinstance,
                        None,
                    )
                };
                match created {
                    Ok(hwnd) => {
                        self.pill_hwnd = hwnd;
                        // Best-effort detach of Win32's implicit cross-thread parent-child input attachment
                        unsafe {
                            let ours = GetCurrentThreadId();
                            let theirs = GetWindowThreadProcessId(found_tray, None);
                            if theirs != 0 && theirs != ours {
                                let _ = AttachThreadInput(ours, theirs, false);
                            }
                        }
                    }
                    Err(_) => {
                        self.tray_hwnd = HWND::default();
                        return;
                    }
                }
            }

            // Compute geometry in Shell_TrayWnd client coordinates
            let mut tray_client = RECT::default();
            if unsafe { GetClientRect(found_tray, &mut tray_client).is_err() } {
                return;
            }
            let tray_w = tray_client.right - tray_client.left;
            let tray_h = tray_client.bottom - tray_client.top;

            let notify_left_client = unsafe {
                FindWindowExW(found_tray, None, w!("TrayNotifyWnd"), None)
                    .ok()
                    .filter(|h| !h.0.is_null() && IsWindowVisible(*h).as_bool())
                    .and_then(|notify_hwnd| {
                        let mut r = RECT::default();
                        if GetWindowRect(notify_hwnd, &mut r).is_ok() {
                            let mut pts = [
                                POINT { x: r.left, y: r.top },
                                POINT {
                                    x: r.right,
                                    y: r.bottom,
                                },
                            ];
                            SetLastError(ERROR_SUCCESS);
                            let mapped = MapWindowPoints(HWND::default(), found_tray, &mut pts);
                            if (mapped != 0 || GetLastError() == ERROR_SUCCESS)
                                && pts[1].x > pts[0].x
                            {
                                return Some(pts[0].x);
                            }
                        }
                        None
                    })
            };

            let dpi = unsafe {
                let d = GetDpiForWindow(found_tray);
                if d >= 72 {
                    d
                } else {
                    96
                }
            };

            let db_chars = self.state.db_display.chars().count();
            let Some(rect) = compute_taskbar_pill_rect(
                tray_w,
                tray_h,
                notify_left_client,
                dpi,
                &self.state.position,
                &self.state.density,
                self.state.offset_x,
                db_chars,
            ) else {
                // Vertical or degenerate taskbar: hide pill cleanly
                unsafe {
                    let _ = ShowWindow(self.pill_hwnd, SW_HIDE);
                }
                self.last_rect = None;
                return;
            };

            if self.last_rect != Some(rect) {
                unsafe {
                    let _ = SetWindowPos(
                        self.pill_hwnd,
                        HWND_TOP,
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                self.last_rect = Some(rect);
            } else {
                // Re-assert Z-order/visibility if Windows 11 XAML taskbar restacked child windows
                let needs_raise = unsafe {
                    !IsWindowVisible(self.pill_hwnd).as_bool()
                        || GetWindow(self.pill_hwnd, GW_HWNDPREV)
                            .is_ok_and(|prev| !prev.0.is_null())
                };
                if needs_raise {
                    unsafe {
                        let _ = SetWindowPos(
                            self.pill_hwnd,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                }
            }

            let light = is_taskbar_light_theme();
            let sig = RenderSig {
                w: rect.width,
                h: rect.height,
                dpi,
                light,
                hovered: self.hovered,
                level: self.state.level,
                db_display: self.state.db_display.clone(),
                density: self.state.density.clone(),
                has_risk: self.state.has_risk,
            };

            if force_redraw || self.last_render.as_ref() != Some(&sig) {
                paint_layered_pill(self.pill_hwnd, &sig);
                self.last_render = Some(sig);
            }
        }

        fn menu_snapshot(&self) -> MenuSnapshot {
            MenuSnapshot {
                status_line: format!(
                    "EnvGuard · {} ({})",
                    self.state.level.short_label(),
                    self.state.db_display
                ),
                dashboard_visible: self.state.dashboard_visible,
                is_prod: self.state.level == EnvLevel::Prod,
                alert_muted: self.state.alert_muted,
            }
        }

        fn emit_event(&self, ev: TaskbarEvent) {
            if !self.stopped.load(Ordering::SeqCst) {
                let _ = self.event_tx.send(ev);
            }
        }
    }

    fn drain_commands_in_tls() -> bool {
        let mut shutdown = false;
        let mut need_end_menu = false;
        let mut borrowed = false;

        TLS_STATE.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                DEFERRED_CMD.set(true);
                return;
            };
            borrowed = true;
            let Some(st) = borrow.as_mut() else {
                return;
            };
            let mut dirty = false;
            loop {
                match st.rx.try_recv() {
                    Ok(TaskbarCmd::Update(next)) => {
                        st.state = next;
                        st.temporarily_hidden = false;
                        dirty = true;
                    }
                    Ok(TaskbarCmd::HideTemporarily) => {
                        st.temporarily_hidden = true;
                        dirty = true;
                    }
                    Ok(TaskbarCmd::Shutdown) => {
                        shutdown = true;
                        if st.menu_open {
                            need_end_menu = true;
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        shutdown = true;
                        if st.menu_open {
                            need_end_menu = true;
                        }
                        break;
                    }
                }
            }
            if shutdown {
                st.set_timer(false);
                st.destroy_all_widgets();
            } else if dirty {
                if st.menu_open {
                    DEFERRED_SYNC.set(true);
                } else {
                    st.ensure_pill_and_sync(false);
                }
            }
        });

        if need_end_menu {
            unsafe {
                let _ = EndMenu();
            }
        }
        if shutdown {
            unsafe {
                PostQuitMessage(0);
            }
            return true;
        }
        if borrowed {
            flush_deferred_in_tls();
        }
        false
    }

    fn show_context_menu_from_tls() {
        // Snapshot menu data & release RefCell borrow BEFORE entering TrackPopupMenuEx modal loop!
        let prepared = TLS_STATE.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                return None;
            };
            let st = borrow.as_mut()?;
            if st.menu_open || st.stopped.load(Ordering::SeqCst) || st.host_hwnd.0.is_null() {
                return None;
            }
            st.menu_open = true;
            Some((st.host_hwnd, st.menu_snapshot()))
        });

        let Some((host_hwnd, snap)) = prepared else {
            return;
        };

        let selected_cmd = unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                clear_menu_open_and_flush();
                return;
            };

            let status_w = wide(&snap.status_line);
            let show_w = wide(if snap.dashboard_visible {
                "收起主面板"
            } else {
                "打开主面板"
            });
            let dev_w = wide("一键切回开发环境");
            let alert_w = wide(if snap.alert_muted {
                "恢复生产全屏警示"
            } else {
                "暂停生产全屏警示"
            });
            let backups_w = wide("打开备份文件夹");
            let quit_w = wide("退出 EnvGuard");

            let _ = AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, PCWSTR(status_w.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_SHOW_MAIN as usize, PCWSTR(show_w.as_ptr()));
            let dev_flags = if snap.is_prod {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            let _ = AppendMenuW(hmenu, dev_flags, CMD_QUICK_DEV as usize, PCWSTR(dev_w.as_ptr()));
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_TOGGLE_ALERT as usize,
                PCWSTR(alert_w.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_OPEN_BACKUPS as usize,
                PCWSTR(backups_w.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_STRING, CMD_QUIT as usize, PCWSTR(quit_w.as_ptr()));

            let mut pt = POINT::default();
            let got_pt = GetCursorPos(&mut pt).is_ok();
            let cmd = if got_pt {
                let _ = SetForegroundWindow(host_hwnd);
                let res = TrackPopupMenuEx(
                    hmenu,
                    (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0,
                    pt.x,
                    pt.y,
                    host_hwnd,
                    None,
                );
                let _ = PostMessageW(host_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                res.0 as u32
            } else {
                0
            };
            let _ = DestroyMenu(hmenu);
            cmd
        };

        clear_menu_open_and_flush();

        let action = match selected_cmd {
            CMD_SHOW_MAIN => Some(MENU_SHOW_MAIN),
            CMD_QUICK_DEV => Some(MENU_QUICK_DEV),
            CMD_TOGGLE_ALERT => Some(MENU_TOGGLE_ALERT),
            CMD_OPEN_BACKUPS => Some(MENU_OPEN_BACKUPS),
            CMD_QUIT => Some(MENU_QUIT),
            _ => None,
        };
        if let Some(id) = action {
            TLS_STATE.with(|cell| {
                if let Ok(borrow) = cell.try_borrow() {
                    if let Some(st) = borrow.as_ref() {
                        st.emit_event(TaskbarEvent::MenuAction(id));
                    }
                }
            });
        }
    }

    fn clear_menu_open_and_flush() {
        let cleared = TLS_STATE.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                DEFERRED_SYNC.set(true);
                return false;
            };
            if let Some(st) = borrow.as_mut() {
                st.menu_open = false;
                return !st.stopped.load(Ordering::SeqCst);
            }
            false
        });
        if cleared {
            flush_deferred_in_tls();
        }
    }

    unsafe extern "system" fn host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_APP_CMD {
            let _ = drain_commands_in_tls();
            return LRESULT(0);
        }
        if msg == WM_TIMER && wparam.0 == TIMER_WATCH {
            let ran = TLS_STATE.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else {
                    DEFERRED_SYNC.set(true);
                    return false;
                };
                if let Some(st) = borrow.as_mut() {
                    if !st.menu_open {
                        st.ensure_pill_and_sync(false);
                        return true;
                    }
                }
                false
            });
            if ran {
                flush_deferred_in_tls();
            }
            return LRESULT(0);
        }
        if msg == WM_SETTINGCHANGE || msg == WM_DISPLAYCHANGE {
            let ran = TLS_STATE.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else {
                    DEFERRED_SYNC.set(true);
                    DEFERRED_FORCE_REDRAW.set(true);
                    return false;
                };
                if let Some(st) = borrow.as_mut() {
                    if st.menu_open {
                        DEFERRED_SYNC.set(true);
                        DEFERRED_FORCE_REDRAW.set(true);
                    } else {
                        st.ensure_pill_and_sync(true);
                        return true;
                    }
                }
                false
            });
            if ran {
                flush_deferred_in_tls();
            }
            return LRESULT(0);
        }

        let taskbar_created_msg = TASKBAR_CREATED_MSG.get();
        if taskbar_created_msg != 0 && msg == taskbar_created_msg {
            let ran = TLS_STATE.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else {
                    DEFERRED_SYNC.set(true);
                    DEFERRED_FORCE_REDRAW.set(true);
                    DEFERRED_RECREATE.set(true);
                    return false;
                };
                if let Some(st) = borrow.as_mut() {
                    if st.menu_open {
                        DEFERRED_SYNC.set(true);
                        DEFERRED_FORCE_REDRAW.set(true);
                        DEFERRED_RECREATE.set(true);
                    } else {
                        st.destroy_pill();
                        st.last_checked_tray = 0;
                        st.ensure_pill_and_sync(true);
                        return true;
                    }
                }
                false
            });
            if ran {
                flush_deferred_in_tls();
            }
            return LRESULT(0);
        }

        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe extern "system" fn pill_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                let ran = TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return false;
                    };
                    if let Some(st) = borrow.as_mut() {
                        if !st.hovered {
                            st.hovered = true;
                            if !st.menu_open {
                                st.ensure_pill_and_sync(false);
                                return true;
                            }
                        }
                    }
                    false
                });
                if ran {
                    flush_deferred_in_tls();
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                let ran = TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return false;
                    };
                    if let Some(st) = borrow.as_mut() {
                        if st.hovered {
                            st.hovered = false;
                            if !st.menu_open {
                                st.ensure_pill_and_sync(false);
                                return true;
                            }
                        }
                    }
                    false
                });
                if ran {
                    flush_deferred_in_tls();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() {
                    let anchor = ScreenRect {
                        x: r.left,
                        y: r.top,
                        width: (r.right - r.left).max(1),
                        height: (r.bottom - r.top).max(1),
                    };
                    TLS_STATE.with(|cell| {
                        if let Ok(borrow) = cell.try_borrow() {
                            if let Some(st) = borrow.as_ref() {
                                st.emit_event(TaskbarEvent::LeftClick(anchor));
                            }
                        }
                    });
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_context_menu_from_tls();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn orb_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_LBUTTONDOWN => {
                let mut pt = POINT::default();
                let mut rc = RECT::default();
                if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() {
                    let started = TLS_STATE.with(|cell| {
                        let Ok(mut borrow) = cell.try_borrow_mut() else {
                            return false;
                        };
                        if let Some(st) = borrow.as_mut() {
                            st.orb_pointer_down = true;
                            st.orb_dragging = false;
                            st.orb_drag_start_cursor = (pt.x, pt.y);
                            st.orb_drag_start_pos = (rc.left, rc.top);
                            return true;
                        }
                        false
                    });
                    if started {
                        let _ = SetCapture(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let mut pt = POINT::default();
                let got_pt = GetCursorPos(&mut pt).is_ok();
                let mut move_to: Option<(i32, i32)> = None;
                let mut need_track_hover = false;
                let mut ran_hover_sync = false;

                TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return;
                    };
                    let Some(st) = borrow.as_mut() else {
                        return;
                    };
                    if st.orb_pointer_down && got_pt {
                        let dx = pt.x - st.orb_drag_start_cursor.0;
                        let dy = pt.y - st.orb_drag_start_cursor.1;
                        let drag_thresh =
                            ((5.0 * (st.orb_size.max(68) as f32 / 68.0)).round() as i32).max(5);
                        if !st.orb_dragging
                            && (dx.abs() >= drag_thresh || dy.abs() >= drag_thresh)
                        {
                            st.orb_dragging = true;
                        }
                        if st.orb_dragging {
                            let nx = st.orb_drag_start_pos.0 + dx;
                            let ny = st.orb_drag_start_pos.1 + dy;
                            st.orb_pos = Some((nx, ny));
                            move_to = Some((nx, ny));
                        }
                    } else {
                        need_track_hover = true;
                        if !st.orb_hovered {
                            st.orb_hovered = true;
                            if !st.menu_open {
                                st.ensure_pill_and_sync(false);
                                ran_hover_sync = true;
                            }
                        }
                    }
                });

                if let Some((nx, ny)) = move_to {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        nx,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                } else if need_track_hover {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                if ran_hover_sync {
                    flush_deferred_in_tls();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                // Read & clear drag state BEFORE calling ReleaseCapture(), because Win32
                // ReleaseCapture() synchronously dispatches WM_CAPTURECHANGED!
                let (was_down, was_dragging) = TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return (false, false);
                    };
                    let Some(st) = borrow.as_mut() else {
                        return (false, false);
                    };
                    let state = (st.orb_pointer_down, st.orb_dragging);
                    st.orb_pointer_down = false;
                    st.orb_dragging = false;
                    state
                });

                if was_down {
                    let _ = ReleaseCapture();
                } else {
                    // Ignore trailing WM_LBUTTONUP from WM_LBUTTONDBLCLK or external press
                    return LRESULT(0);
                }

                let mut rc = RECT::default();
                let got_rc = GetWindowRect(hwnd, &mut rc).is_ok();
                if !got_rc {
                    flush_deferred_in_tls();
                    return LRESULT(0);
                }

                if was_dragging {
                    finalize_orb_drag_from_tls(hwnd, rc);
                } else {
                    let anchor = ScreenRect {
                        x: rc.left,
                        y: rc.top,
                        width: (rc.right - rc.left).max(1),
                        height: (rc.bottom - rc.top).max(1),
                    };
                    TLS_STATE.with(|cell| {
                        if let Ok(borrow) = cell.try_borrow() {
                            if let Some(st) = borrow.as_ref() {
                                st.emit_event(TaskbarEvent::LeftClick(anchor));
                            }
                        }
                    });
                }
                flush_deferred_in_tls();
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // If capture was unexpectedly stolen mid-drag (e.g. Alt-Tab / UAC),
                // finalize drag cleanly so the orb clamps inside work area and persists.
                let was_dragging = TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return false;
                    };
                    if let Some(st) = borrow.as_mut() {
                        let d = st.orb_dragging;
                        st.orb_pointer_down = false;
                        st.orb_dragging = false;
                        return d;
                    }
                    false
                });
                if was_dragging {
                    let mut rc = RECT::default();
                    if GetWindowRect(hwnd, &mut rc).is_ok() {
                        finalize_orb_drag_from_tls(hwnd, rc);
                    }
                    flush_deferred_in_tls();
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                let ran = TLS_STATE.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        DEFERRED_SYNC.set(true);
                        return false;
                    };
                    if let Some(st) = borrow.as_mut() {
                        if st.orb_hovered {
                            st.orb_hovered = false;
                            if !st.menu_open {
                                st.ensure_pill_and_sync(false);
                                return true;
                            }
                        }
                    }
                    false
                });
                if ran {
                    flush_deferred_in_tls();
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                TLS_STATE.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(st) = borrow.as_mut() {
                            st.orb_pointer_down = false;
                            st.orb_dragging = false;
                            st.emit_event(TaskbarEvent::OpenDashboard);
                        }
                    }
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_context_menu_from_tls();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn finalize_orb_drag_from_tls(hwnd: HWND, rc: RECT) {
        let cur_w = (rc.right - rc.left).max(44);
        let cur_h = (rc.bottom - rc.top).max(44);
        let center_x = rc.left + cur_w / 2;
        let center_y = rc.top + cur_h / 2;
        let dpi = monitor_dpi_for_point(center_x, center_y);
        let new_size = orb_canvas_px(dpi);
        let work = monitor_work_area_for_point(center_x, center_y);
        let (cx, cy) = clamp_panel_in_rect(rc.left, rc.top, new_size, new_size, work);

        let mut repaint_sig: Option<OrbRenderSig> = None;
        TLS_STATE.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                DEFERRED_SYNC.set(true);
                return;
            };
            let Some(st) = borrow.as_mut() else {
                return;
            };
            st.orb_pos = Some((cx, cy));
            st.orb_size = new_size;
            let sig = OrbRenderSig {
                size: new_size,
                dpi,
                hovered: st.orb_hovered,
                level: st.state.level,
                has_risk: st.state.has_risk,
            };
            if st.last_orb_render.as_ref() != Some(&sig) {
                st.last_orb_render = Some(sig.clone());
                repaint_sig = Some(sig);
            }
            st.emit_event(TaskbarEvent::OrbMoved(cx, cy));
        });

        unsafe {
            if cx != rc.left || cy != rc.top || new_size != cur_w || new_size != cur_h {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    cx,
                    cy,
                    new_size,
                    new_size,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        if let Some(sig) = repaint_sig {
            paint_layered_orb(hwnd, &sig);
        }
    }

    struct ExitSignalGuard(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for ExitSignalGuard {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.0;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
    }

    pub fn run_taskbar_thread(
        rx: mpsc::Receiver<TaskbarCmd>,
        event_tx: UnboundedSender<TaskbarEvent>,
        stopped: Arc<AtomicBool>,
        host_hwnd_out: Arc<AtomicIsize>,
        exited: Arc<(Mutex<bool>, Condvar)>,
    ) {
        let _exit_guard = ExitSignalGuard(exited);
        let Ok(hmod) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let hinstance: HINSTANCE = hmod.into();
        let host_class = wide("EnvGuardTaskbarHost");
        let pill_class = wide("EnvGuardTaskbarPill");
        let orb_class = wide("EnvGuardDesktopOrb");

        unsafe {
            let wc_host = WNDCLASSW {
                lpfnWndProc: Some(host_wnd_proc),
                hInstance: hinstance,
                lpszClassName: PCWSTR(host_class.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc_host);

            let wc_pill = WNDCLASSW {
                lpfnWndProc: Some(pill_wnd_proc),
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                lpszClassName: PCWSTR(pill_class.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc_pill);

            let wc_orb = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(orb_wnd_proc),
                hInstance: hinstance,
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                lpszClassName: PCWSTR(orb_class.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc_orb);
        }

        let host_hwnd = match unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(host_class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                hinstance,
                None,
            )
        } {
            Ok(h) => h,
            Err(_) => return,
        };

        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        TASKBAR_CREATED_MSG.set(taskbar_created_msg);
        DEFERRED_CMD.set(false);
        DEFERRED_SYNC.set(false);
        DEFERRED_FORCE_REDRAW.set(false);
        DEFERRED_RECREATE.set(false);

        TLS_STATE.with(|cell| {
            *cell.borrow_mut() = Some(ThreadState {
                hinstance,
                pill_class,
                orb_class,
                host_hwnd,
                tray_hwnd: HWND::default(),
                pill_hwnd: HWND::default(),
                orb_hwnd: HWND::default(),
                last_checked_tray: 0,
                last_integrity_ok: false,
                timer_active: false,
                hovered: false,
                orb_hovered: false,
                orb_pos: None,
                orb_size: 0,
                orb_pointer_down: false,
                orb_dragging: false,
                orb_drag_start_cursor: (0, 0),
                orb_drag_start_pos: (0, 0),
                menu_open: false,
                temporarily_hidden: false,
                state: TaskbarPillState::default(),
                last_rect: None,
                last_render: None,
                last_orb_render: None,
                last_tray_icon_px: tray_icon_physical_size(),
                last_app_dark: is_windows_app_dark_theme(),
                rx,
                event_tx,
                stopped: Arc::clone(&stopped),
            });
        });

        // Publish host_hwnd BEFORE initial drain so concurrent callers can wake us reliably
        host_hwnd_out.store(host_hwnd.0 as isize, Ordering::SeqCst);

        // Drain any commands queued during startup before blocking in GetMessageW
        if !drain_commands_in_tls() {
            unsafe {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        host_hwnd_out.store(0, Ordering::SeqCst);
        let st_opt = TLS_STATE.with(|cell| cell.borrow_mut().take());
        if let Some(mut st) = st_opt {
            st.set_timer(false);
            st.destroy_all_widgets();
        }
        TASKBAR_CREATED_MSG.set(0);
        unsafe {
            let _ = DestroyWindow(host_hwnd);
        }
    }

    // -------------------------------------------------------------------------
    // High-DPI Premultiplied BGRA Rounded Pill + Antialiased GDI Text Renderer
    // -------------------------------------------------------------------------

    fn blend_over(dst: &mut [u8], r: u8, g: u8, b: u8, a: u8) {
        if a == 0 {
            return;
        }
        let sa = a as u32;
        let inv = 255 - sa;
        let sb = (b as u32 * sa + 127) / 255;
        let sg = (g as u32 * sa + 127) / 255;
        let sr = (r as u32 * sa + 127) / 255;

        let db = dst[0] as u32;
        let dg = dst[1] as u32;
        let dr = dst[2] as u32;
        let da = dst[3] as u32;

        dst[0] = (sb + (db * inv + 127) / 255).min(255) as u8;
        dst[1] = (sg + (dg * inv + 127) / 255).min(255) as u8;
        dst[2] = (sr + (dr * inv + 127) / 255).min(255) as u8;
        dst[3] = (sa + (da * inv + 127) / 255).min(255) as u8;
    }

    fn sd_rounded_box(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
        let qx = px.abs() - half_w + radius;
        let qy = py.abs() - half_h + radius;
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        outside + inside - radius
    }

    struct PillPalette {
        bg_top: (u8, u8, u8, u8),
        bg_bot: (u8, u8, u8, u8),
        border: (u8, u8, u8, u8),
        dot: (u8, u8, u8),
        title: (u8, u8, u8),
        sub: (u8, u8, u8),
    }

    fn palette_for(level: EnvLevel, light: bool, hovered: bool) -> PillPalette {
        let bump = |a: u8, delta: u8| a.saturating_add(if hovered { delta } else { 0 });
        match level {
            EnvLevel::Prod => PillPalette {
                bg_top: (244, 63, 94, bump(238, 17)),
                bg_bot: (215, 29, 64, bump(242, 13)),
                border: (255, 176, 190, bump(145, 55)),
                dot: (255, 255, 255),
                title: (255, 255, 255),
                sub: (255, 228, 232),
            },
            EnvLevel::Dev => {
                if light {
                    PillPalette {
                        bg_top: (224, 248, 238, bump(236, 16)),
                        bg_bot: (206, 242, 228, bump(240, 14)),
                        border: (16, 150, 104, bump(145, 45)),
                        dot: (5, 150, 105),
                        title: (6, 78, 59),
                        sub: (6, 95, 70),
                    }
                } else {
                    PillPalette {
                        bg_top: (17, 46, 38, bump(228, 18)),
                        bg_bot: (13, 36, 30, bump(234, 16)),
                        border: (52, 211, 153, bump(135, 50)),
                        dot: (52, 211, 153),
                        title: (236, 253, 245),
                        sub: (167, 243, 208),
                    }
                }
            }
            EnvLevel::Unknown => {
                if light {
                    PillPalette {
                        bg_top: (254, 243, 214, bump(236, 16)),
                        bg_bot: (253, 232, 186, bump(240, 14)),
                        border: (217, 119, 6, bump(145, 45)),
                        dot: (217, 119, 6),
                        title: (120, 53, 15),
                        sub: (146, 64, 14),
                    }
                } else {
                    PillPalette {
                        bg_top: (46, 34, 16, bump(228, 18)),
                        bg_bot: (36, 26, 12, bump(234, 16)),
                        border: (251, 191, 36, bump(135, 45)),
                        dot: (251, 191, 36),
                        title: (254, 243, 199),
                        sub: (253, 230, 138),
                    }
                }
            }
            EnvLevel::Error => {
                if light {
                    PillPalette {
                        bg_top: (236, 240, 245, bump(236, 16)),
                        bg_bot: (224, 230, 238, bump(240, 14)),
                        border: (100, 116, 139, bump(135, 45)),
                        dot: (100, 116, 139),
                        title: (30, 41, 59),
                        sub: (51, 65, 85),
                    }
                } else {
                    PillPalette {
                        bg_top: (28, 33, 42, bump(228, 18)),
                        bg_bot: (22, 26, 34, bump(234, 16)),
                        border: (148, 163, 184, bump(130, 45)),
                        dot: (148, 163, 184),
                        title: (241, 245, 249),
                        sub: (203, 213, 225),
                    }
                }
            }
        }
    }

    fn truncate_chars(text: &str, max_chars: usize) -> String {
        let count = text.chars().count();
        if count <= max_chars || max_chars <= 1 {
            return text.to_string();
        }
        let mut s: String = text.chars().take(max_chars - 1).collect();
        s.push('…');
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn composite_gdi_text(
        dst_bgra: &mut [u8],
        w: i32,
        h: i32,
        text: &str,
        x: i32,
        y: i32,
        font_px: i32,
        weight: i32,
        face: &str,
        color: (u8, u8, u8),
        centered: bool,
    ) {
        if text.is_empty() || w <= 0 || h <= 0 {
            return;
        }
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
                    let old_bmp = SelectObject(mem_dc, hbmp);
                    std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);

                    let mut lf = LOGFONTW {
                        lfHeight: -font_px,
                        lfWeight: weight,
                        lfCharSet: DEFAULT_CHARSET,
                        lfOutPrecision: OUT_TT_PRECIS,
                        lfClipPrecision: CLIP_DEFAULT_PRECIS,
                        lfQuality: ANTIALIASED_QUALITY,
                        lfPitchAndFamily: DEFAULT_PITCH.0 | FF_DONTCARE.0,
                        ..Default::default()
                    };
                    for (i, ch) in face.encode_utf16().take(31).enumerate() {
                        lf.lfFaceName[i] = ch;
                    }
                    let hfont = CreateFontIndirectW(&lf);
                    let old_font = SelectObject(mem_dc, hfont);
                    SetBkMode(mem_dc, TRANSPARENT);
                    SetTextAlign(
                        mem_dc,
                        if centered {
                            TA_CENTER | TA_TOP
                        } else {
                            TA_LEFT | TA_TOP
                        },
                    );
                    SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));

                    let wide_txt: Vec<u16> = text.encode_utf16().collect();
                    let _ = TextOutW(mem_dc, x, y, &wide_txt);
                    let _ = GdiFlush();

                    let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    for (src_px, dst_px) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst_bgra.as_chunks_mut::<4>().0.iter_mut())
                    {
                        let cov = src_px[2];
                        if cov > 0 {
                            blend_over(dst_px, color.0, color.1, color.2, cov);
                        }
                    }

                    SelectObject(mem_dc, old_font);
                    let _ = DeleteObject(hfont);
                    SelectObject(mem_dc, old_bmp);
                }
                let _ = DeleteObject(hbmp);
            }
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
        }
    }

    fn paint_layered_pill(hwnd: HWND, sig: &RenderSig) {
        let w = sig.w.max(1);
        let h = sig.h.max(1);
        let scale = (sig.dpi.max(72) as f32) / 96.0;
        let pal = palette_for(sig.level, sig.light, sig.hovered);

        let mut buf = vec![0u8; (w * h * 4) as usize];
        let half_w = w as f32 * 0.5;
        let half_h = h as f32 * 0.5;
        let radius = (7.0 * scale).min(half_h - 1.0).max(3.0);
        let border_w = (1.0 * scale).max(1.0);

        // Status indicator dot center
        let dot_r = (3.4 * scale).max(2.5);
        let dot_cx = (11.0 * scale).max(dot_r + 4.0);
        let dot_cy = half_h;

        // Optional risk cue dot in top-right corner
        let risk_r = (2.8 * scale).max(2.2);
        let risk_cx = w as f32 - (6.5 * scale);
        let risk_cy = (6.5 * scale).max(risk_r + 2.0);

        for py in 0..h {
            let t = py as f32 / (h as f32).max(1.0);
            let bg_r = (pal.bg_top.0 as f32 + (pal.bg_bot.0 as f32 - pal.bg_top.0 as f32) * t) as u8;
            let bg_g = (pal.bg_top.1 as f32 + (pal.bg_bot.1 as f32 - pal.bg_top.1 as f32) * t) as u8;
            let bg_b = (pal.bg_top.2 as f32 + (pal.bg_bot.2 as f32 - pal.bg_top.2 as f32) * t) as u8;
            let bg_a = (pal.bg_top.3 as f32 + (pal.bg_bot.3 as f32 - pal.bg_top.3 as f32) * t) as u8;

            for px in 0..w {
                let fx = px as f32 + 0.5 - half_w;
                let fy = py as f32 + 0.5 - half_h;
                let d = sd_rounded_box(fx, fy, half_w - 0.5, half_h - 0.5, radius);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }

                let off = ((py * w + px) * 4) as usize;
                let dst = &mut buf[off..off + 4];
                let fill_a = ((bg_a as f32 * cov).round() as u8).max(if d < -0.5 { 38 } else { 0 });
                blend_over(dst, bg_r, bg_g, bg_b, fill_a);

                if d > -border_w - 0.6 && d < 0.5 {
                    let b_cov = (1.0 - (d + border_w * 0.5).abs() / (border_w * 0.5 + 0.6))
                        .clamp(0.0, 1.0);
                    let ba = (pal.border.3 as f32 * b_cov * cov).round() as u8;
                    blend_over(dst, pal.border.0, pal.border.1, pal.border.2, ba);
                }

                // Status dot
                let dd = ((px as f32 + 0.5 - dot_cx).powi(2) + (py as f32 + 0.5 - dot_cy).powi(2))
                    .sqrt();
                let dcov = (dot_r + 0.5 - dd).clamp(0.0, 1.0);
                if dcov > 0.0 {
                    blend_over(
                        dst,
                        pal.dot.0,
                        pal.dot.1,
                        pal.dot.2,
                        (255.0 * dcov).round() as u8,
                    );
                }

                // Risk amber badge dot
                if sig.has_risk {
                    let rd = ((px as f32 + 0.5 - risk_cx).powi(2)
                        + (py as f32 + 0.5 - risk_cy).powi(2))
                    .sqrt();
                    let rcov = (risk_r + 0.5 - rd).clamp(0.0, 1.0);
                    if rcov > 0.0 {
                        blend_over(dst, 251, 191, 36, (255.0 * rcov).round() as u8);
                    }
                }
            }
        }

        // Draw crisp labels
        let text_x = (19.0 * scale).round() as i32;
        if sig.density == "compact" {
            let short = match sig.level {
                EnvLevel::Prod => "生产",
                EnvLevel::Dev => "开发",
                EnvLevel::Unknown => "未知",
                EnvLevel::Error => "异常",
            };
            let font_px = (12.5 * scale).round() as i32;
            let text_y = ((h - font_px) / 2 - (1.0 * scale).round() as i32).max(0);
            composite_gdi_text(
                &mut buf,
                w,
                h,
                short,
                text_x,
                text_y,
                font_px,
                700,
                "Microsoft YaHei UI",
                pal.title,
                false,
            );
        } else {
            let title = match sig.level {
                EnvLevel::Prod => "生产 PROD",
                EnvLevel::Dev => "开发 DEV",
                EnvLevel::Unknown => "未知 ENV",
                EnvLevel::Error => "异常 ERR",
            };
            let title_px = (11.0 * scale).round() as i32;
            let sub_px = (10.5 * scale).round() as i32;
            let total_h = title_px + sub_px + (1.0 * scale).round() as i32;
            let top_y = ((h - total_h) / 2 - (1.0 * scale).round() as i32).max(1);

            let max_db_chars = (((w - text_x - (8.0 * scale) as i32).max(24)) as f32
                / (6.2 * scale))
                .floor() as usize;
            let db_text = truncate_chars(&sig.db_display, max_db_chars.clamp(6, 20));

            composite_gdi_text(
                &mut buf,
                w,
                h,
                title,
                text_x,
                top_y,
                title_px,
                700,
                "Microsoft YaHei UI",
                pal.title,
                false,
            );
            composite_gdi_text(
                &mut buf,
                w,
                h,
                &db_text,
                text_x,
                top_y + title_px + (1.0 * scale).round() as i32,
                sub_px,
                500,
                "Cascadia Code",
                pal.sub,
                false,
            );
        }

        upload_layered_bgra(hwnd, &buf, w, h);
    }

    /// 4x4 supersampled GDI text compositing for Retina-crisp typography on small floating widgets.
    #[allow(clippy::too_many_arguments)]
    fn composite_gdi_text_ssaa(
        dst_bgra: &mut [u8],
        w: i32,
        h: i32,
        text: &str,
        x: f32,
        y: f32,
        font_px: f32,
        weight: i32,
        face: &str,
        color: (u8, u8, u8),
        shadow_alpha: u8,
        centered: bool,
    ) {
        if text.is_empty() || w <= 0 || h <= 0 {
            return;
        }
        const SS: i32 = 4;
        let sw = w * SS;
        let sh = h * SS;
        let hi_font = (font_px * SS as f32).round().max(8.0) as i32;
        let hi_x = (x * SS as f32).round() as i32;
        let hi_y = (y * SS as f32).round() as i32;

        unsafe {
            let screen_dc = GetDC(HWND::default());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: sw,
                    biHeight: -sh,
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
                    let old_bmp = SelectObject(mem_dc, hbmp);
                    std::ptr::write_bytes(bits as *mut u8, 0, (sw * sh * 4) as usize);

                    let mut lf = LOGFONTW {
                        lfHeight: -hi_font,
                        lfWeight: weight,
                        lfCharSet: DEFAULT_CHARSET,
                        lfOutPrecision: OUT_TT_PRECIS,
                        lfClipPrecision: CLIP_DEFAULT_PRECIS,
                        lfQuality: ANTIALIASED_QUALITY,
                        lfPitchAndFamily: DEFAULT_PITCH.0 | FF_DONTCARE.0,
                        ..Default::default()
                    };
                    for (i, ch) in face.encode_utf16().take(31).enumerate() {
                        lf.lfFaceName[i] = ch;
                    }
                    let hfont = CreateFontIndirectW(&lf);
                    let old_font = SelectObject(mem_dc, hfont);
                    SetBkMode(mem_dc, TRANSPARENT);
                    SetTextAlign(
                        mem_dc,
                        if centered {
                            TA_CENTER | TA_TOP
                        } else {
                            TA_LEFT | TA_TOP
                        },
                    );
                    SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));

                    let wide_txt: Vec<u16> = text.encode_utf16().collect();
                    let _ = TextOutW(mem_dc, hi_x, hi_y, &wide_txt);
                    let _ = GdiFlush();

                    let src = std::slice::from_raw_parts(bits as *const u8, (sw * sh * 4) as usize);
                    let mut cov_grid = vec![0u8; (w * h) as usize];
                    for py in 0..h {
                        for px in 0..w {
                            let mut sum = 0u32;
                            for sy in 0..SS {
                                let row_off = ((py * SS + sy) * sw) as usize;
                                for sx in 0..SS {
                                    let idx = (row_off + (px * SS + sx) as usize) * 4;
                                    sum += src[idx + 2] as u32;
                                }
                            }
                            cov_grid[(py * w + px) as usize] =
                                ((sum + 8) / (SS * SS) as u32).min(255) as u8;
                        }
                    }

                    // Soft 1px vertical text drop shadow for legibility over glass sheen
                    if shadow_alpha > 0 {
                        for py in 0..h {
                            for px in 0..w {
                                if py > 0 {
                                    let scov = cov_grid[((py - 1) * w + px) as usize];
                                    if scov > 0 {
                                        let a =
                                            ((scov as u32 * shadow_alpha as u32 + 127) / 255) as u8;
                                        let off = ((py * w + px) * 4) as usize;
                                        blend_over(&mut dst_bgra[off..off + 4], 4, 6, 10, a);
                                    }
                                }
                            }
                        }
                    }

                    for py in 0..h {
                        for px in 0..w {
                            let cov = cov_grid[(py * w + px) as usize];
                            if cov > 0 {
                                let off = ((py * w + px) * 4) as usize;
                                blend_over(
                                    &mut dst_bgra[off..off + 4],
                                    color.0,
                                    color.1,
                                    color.2,
                                    cov,
                                );
                            }
                        }
                    }

                    SelectObject(mem_dc, old_font);
                    let _ = DeleteObject(hfont);
                    SelectObject(mem_dc, old_bmp);
                }
                let _ = DeleteObject(hbmp);
            }
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
        }
    }

    fn lerp_u8(a: u8, b: u8, t: f32) -> f32 {
        a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)
    }

    fn paint_layered_orb(hwnd: HWND, sig: &OrbRenderSig) {
        let size = sig.size.max(44);
        let scale = (sig.dpi.max(72) as f32) / 96.0;
        let mut buf = vec![0u8; (size * size * 4) as usize];

        struct OrbTheme {
            core_top: (u8, u8, u8),
            core_bot: (u8, u8, u8),
            bloom: (u8, u8, u8),
            ring_top: (u8, u8, u8),
            ring_bot: (u8, u8, u8),
            shadow_tint: (u8, u8, u8),
            title_col: (u8, u8, u8),
            sub_col: (u8, u8, u8),
            cn_label: &'static str,
            en_label: &'static str,
        }

        let theme = match sig.level {
            EnvLevel::Prod => OrbTheme {
                core_top: (42, 13, 22),
                core_bot: (19, 7, 12),
                bloom: (251, 113, 133),
                ring_top: (253, 164, 175),
                ring_bot: (225, 29, 72),
                shadow_tint: (120, 14, 38),
                title_col: (255, 245, 247),
                sub_col: (253, 164, 175),
                cn_label: "生产",
                en_label: "PROD",
            },
            EnvLevel::Dev => OrbTheme {
                core_top: (14, 34, 28),
                core_bot: (9, 17, 15),
                bloom: (52, 211, 153),
                ring_top: (110, 231, 183),
                ring_bot: (5, 150, 105),
                shadow_tint: (6, 78, 59),
                title_col: (242, 254, 249),
                sub_col: (110, 231, 183),
                cn_label: "开发",
                en_label: "DEV",
            },
            EnvLevel::Unknown => OrbTheme {
                core_top: (38, 28, 14),
                core_bot: (20, 15, 9),
                bloom: (251, 191, 36),
                ring_top: (253, 230, 138),
                ring_bot: (217, 119, 6),
                shadow_tint: (120, 53, 15),
                title_col: (255, 250, 235),
                sub_col: (252, 211, 77),
                cn_label: "未知",
                en_label: "ENV",
            },
            EnvLevel::Error => OrbTheme {
                core_top: (28, 34, 44),
                core_bot: (15, 18, 24),
                bloom: (148, 163, 184),
                ring_top: (203, 213, 225),
                ring_bot: (100, 116, 139),
                shadow_tint: (15, 23, 42),
                title_col: (241, 245, 249),
                sub_col: (148, 163, 184),
                cn_label: "异常",
                en_label: "ERR",
            },
        };

        // 51dp jewel-glass orb centered slightly above midpoint so bottom drop shadow breathes
        let cx = size as f32 * 0.5;
        let cy = size as f32 * 0.475;
        let radius = (25.5 * scale).min(size as f32 * 0.42).max(16.0);
        let ring_w = (1.55 * scale).max(1.3);
        let inner_r = radius - ring_w;

        // Soft elevation shadow parameters
        let shadow_cy = cy + 2.6 * scale;
        let shadow_spread = 6.2 * scale;
        let hover_lift: f32 = if sig.hovered { 1.12 } else { 1.0 };

        // Sleek glowing risk jewel pip at upper-right rim (no cartoon black stroke)
        let risk_r = (3.3 * scale).max(2.6);
        let risk_cx = cx + radius * 0.72;
        let risk_cy = cy - radius * 0.72;

        // 4x4 SSAA pixel loop: zero jagged edges, zero dark fringe around outer ring
        const SS: usize = 4;
        let inv_ss = 1.0 / (SS * SS) as f32;

        for py in 0..size {
            for px in 0..size {
                let mut acc_b = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_r = 0.0f32;
                let mut acc_a = 0.0f32;

                for sy in 0..SS {
                    let fy = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    for sx in 0..SS {
                        let fx = px as f32 + (sx as f32 + 0.5) / SS as f32;

                        // Premultiplied sample accumulator (r, g, b, a in 0..=1)
                        let mut sr = 0.0f32;
                        let mut sg = 0.0f32;
                        let mut sb = 0.0f32;
                        let mut sa = 0.0f32;

                        let over = |sr: &mut f32,
                                    sg: &mut f32,
                                    sb: &mut f32,
                                    sa: &mut f32,
                                    cr: f32,
                                    cg: f32,
                                    cb: f32,
                                    ca: f32| {
                            let inv = 1.0 - ca;
                            *sr = cr * ca + *sr * inv;
                            *sg = cg * ca + *sg * inv;
                            *sb = cb * ca + *sb * inv;
                            *sa = ca + *sa * inv;
                        };

                        let dx = fx - cx;
                        let dy = fy - cy;
                        let dist = (dx * dx + dy * dy).sqrt();

                        // 1. Soft drop shadow + subtle ambient tint outside orb
                        let sdx = fx - cx;
                        let sdy = fy - shadow_cy;
                        let sdist = (sdx * sdx + sdy * sdy).sqrt() - radius;
                        if sdist < shadow_spread {
                            let t = (sdist.max(0.0) / shadow_spread).clamp(0.0, 1.0);
                            let falloff = (1.0 - t).powi(3);
                            let sh_a = (if sig.hovered { 0.34 } else { 0.26 }) * falloff;
                            if sh_a > 0.004 {
                                over(
                                    &mut sr,
                                    &mut sg,
                                    &mut sb,
                                    &mut sa,
                                    theme.shadow_tint.0 as f32 / 255.0 * 0.35,
                                    theme.shadow_tint.1 as f32 / 255.0 * 0.35,
                                    theme.shadow_tint.2 as f32 / 255.0 * 0.35,
                                    sh_a,
                                );
                            }
                        }

                        // 2. Orb body: outer metallic gradient ring + obsidian-glass core
                        if dist <= radius {
                            let ny = ((dy / radius) * 0.5 + 0.5).clamp(0.0, 1.0);
                            if dist >= inner_r {
                                // Pure metallic gradient ring — zero dark core bleed on outer edge!
                                let rr = (lerp_u8(theme.ring_top.0, theme.ring_bot.0, ny) * hover_lift)
                                    .min(255.0)
                                    / 255.0;
                                let rg = (lerp_u8(theme.ring_top.1, theme.ring_bot.1, ny) * hover_lift)
                                    .min(255.0)
                                    / 255.0;
                                let rb = (lerp_u8(theme.ring_top.2, theme.ring_bot.2, ny) * hover_lift)
                                    .min(255.0)
                                    / 255.0;
                                over(&mut sr, &mut sg, &mut sb, &mut sa, rr, rg, rb, 0.96);
                            } else {
                                // Deep glass interior gradient
                                let mut cr = lerp_u8(theme.core_top.0, theme.core_bot.0, ny) * hover_lift;
                                let mut cg = lerp_u8(theme.core_top.1, theme.core_bot.1, ny) * hover_lift;
                                let mut cb = lerp_u8(theme.core_top.2, theme.core_bot.2, ny) * hover_lift;

                                // Soft top-left radial color bloom inside glass
                                let bx = (fx - (cx - radius * 0.32)) / (radius * 1.15);
                                let by = (fy - (cy - radius * 0.42)) / (radius * 1.15);
                                let bdist = (bx * bx + by * by).sqrt();
                                if bdist < 1.0 {
                                    let bstr = (1.0 - bdist).powi(2) * (if sig.hovered { 0.30 } else { 0.22 });
                                    cr += (theme.bloom.0 as f32 - cr) * bstr;
                                    cg += (theme.bloom.1 as f32 - cg) * bstr;
                                    cb += (theme.bloom.2 as f32 - cb) * bstr;
                                }

                                // Subtle curved glass specular crescent along upper arc
                                if dy < -radius * 0.08 {
                                    let top_band = ((-dy - radius * 0.08) / (radius * 0.92)).clamp(0.0, 1.0);
                                    let radial_fade = (1.0 - (dx / inner_r).powi(2)).max(0.0);
                                    let spec = top_band.powf(1.8) * radial_fade * 0.14;
                                    cr += (255.0 - cr) * spec;
                                    cg += (255.0 - cg) * spec;
                                    cb += (255.0 - cb) * spec;
                                }

                                // Delicate luminous inner rim sheen right inside the ring
                                let edge_prox = ((dist - (inner_r - 2.6 * scale)) / (2.6 * scale)).clamp(0.0, 1.0);
                                if edge_prox > 0.0 {
                                    let rim_a = edge_prox.powi(2) * 0.22;
                                    cr += (theme.bloom.0 as f32 - cr) * rim_a;
                                    cg += (theme.bloom.1 as f32 - cg) * rim_a;
                                    cb += (theme.bloom.2 as f32 - cb) * rim_a;
                                }

                                over(
                                    &mut sr,
                                    &mut sg,
                                    &mut sb,
                                    &mut sa,
                                    (cr / 255.0).clamp(0.0, 1.0),
                                    (cg / 255.0).clamp(0.0, 1.0),
                                    (cb / 255.0).clamp(0.0, 1.0),
                                    0.97,
                                );
                            }
                        }

                        // 3. Sleek glowing amber risk pip (soft glow halo + luminous jewel, zero black stroke)
                        if sig.has_risk {
                            let rdx = fx - risk_cx;
                            let rdy = fy - risk_cy;
                            let rdist = (rdx * rdx + rdy * rdy).sqrt();
                            let halo_r = risk_r + 2.4 * scale;
                            if rdist < halo_r && rdist >= risk_r {
                                let ht = 1.0 - (rdist - risk_r) / (halo_r - risk_r);
                                over(
                                    &mut sr,
                                    &mut sg,
                                    &mut sb,
                                    &mut sa,
                                    251.0 / 255.0,
                                    191.0 / 255.0,
                                    36.0 / 255.0,
                                    ht.powi(2) * 0.45,
                                );
                            }
                            if rdist <= risk_r {
                                let gt = ((rdy / risk_r) * 0.5 + 0.5).clamp(0.0, 1.0);
                                let mut pr = lerp_u8(254, 245, gt);
                                let mut pg = lerp_u8(224, 158, gt);
                                let mut pb = lerp_u8(110, 11, gt);
                                // Tiny white specular pinpoint at top-left of jewel
                                let gdx = rdx + risk_r * 0.28;
                                let gdy = rdy + risk_r * 0.28;
                                let gdist = (gdx * gdx + gdy * gdy).sqrt() / (risk_r * 0.55);
                                if gdist < 1.0 {
                                    let gl = (1.0 - gdist).powi(2) * 0.65;
                                    pr += (255.0 - pr) * gl;
                                    pg += (255.0 - pg) * gl;
                                    pb += (255.0 - pb) * gl;
                                }
                                over(
                                    &mut sr,
                                    &mut sg,
                                    &mut sb,
                                    &mut sa,
                                    pr / 255.0,
                                    pg / 255.0,
                                    pb / 255.0,
                                    1.0,
                                );
                            }
                        }

                        acc_r += sr;
                        acc_g += sg;
                        acc_b += sb;
                        acc_a += sa;
                    }
                }

                let a = (acc_a * inv_ss * 255.0).round().clamp(0.0, 255.0) as u8;
                if a > 0 {
                    let off = ((py * size + px) * 4) as usize;
                    buf[off] = (acc_b * inv_ss * 255.0).round().clamp(0.0, 255.0) as u8;
                    buf[off + 1] = (acc_g * inv_ss * 255.0).round().clamp(0.0, 255.0) as u8;
                    buf[off + 2] = (acc_r * inv_ss * 255.0).round().clamp(0.0, 255.0) as u8;
                    buf[off + 3] = a;
                }
            }
        }

        // 4x4 SSAA Retina Typography centered cleanly inside the glass orb
        let cn_px = 12.6 * scale;
        let en_px = 8.0 * scale;
        let gap = 1.2 * scale;
        let total_h = cn_px + en_px + gap;
        let top_y = (cy - total_h * 0.5 - 0.6 * scale).max(2.0);

        composite_gdi_text_ssaa(
            &mut buf,
            size,
            size,
            theme.cn_label,
            cx,
            top_y,
            cn_px,
            600,
            "Microsoft YaHei UI",
            theme.title_col,
            95,
            true,
        );
        composite_gdi_text_ssaa(
            &mut buf,
            size,
            size,
            theme.en_label,
            cx,
            top_y + cn_px + gap,
            en_px,
            700,
            "Cascadia Code",
            theme.sub_col,
            70,
            true,
        );

        upload_layered_bgra(hwnd, &buf, size, size);
    }

    fn upload_layered_bgra(hwnd: HWND, buf: &[u8], w: i32, h: i32) {
        // Upload bitmap via UpdateLayeredWindow with pptDst = None (position owned by SetWindowPos)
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
                    let old = SelectObject(mem_dc, hbmp);
                    std::ptr::copy_nonoverlapping(buf.as_ptr(), bits as *mut u8, buf.len());
                    let size = SIZE { cx: w, cy: h };
                    let pt_src = POINT { x: 0, y: 0 };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    let _ = UpdateLayeredWindow(
                        hwnd,
                        HDC::default(),
                        None,
                        Some(&size),
                        mem_dc,
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );
                    SelectObject(mem_dc, old);
                }
                let _ = DeleteObject(hbmp);
            }
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_taskbar_pill_rect_right_and_left_and_vertical() {
        // Vertical taskbar returns None (graceful hide)
        assert!(compute_taskbar_pill_rect(64, 1080, None, 96, "right", "standard", 0, 8).is_none());

        // Win11 1920x48 at 96 DPI with TrayNotifyWnd starting at x=1700
        let r = compute_taskbar_pill_rect(1920, 48, Some(1700), 96, "right", "standard", 0, 8)
            .expect("valid horizontal rect");
        assert_eq!(r.height, 38);
        assert_eq!(r.y, 5);
        assert_eq!(r.x + r.width + 8, 1700);

        // Compact pill is narrower than standard
        let rc = compute_taskbar_pill_rect(1920, 48, Some(1700), 96, "right", "compact", 0, 16)
            .expect("valid compact rect");
        assert!(rc.width < r.width);

        // Left placement clamps safely inside bounds even with huge negative offset
        let rl = compute_taskbar_pill_rect(1920, 48, Some(1700), 96, "left", "standard", -999, 8)
            .expect("valid left rect");
        assert_eq!(rl.x, 4);

        // Right placement with huge positive offset clamps inside tray right margin
        let rr = compute_taskbar_pill_rect(1920, 48, Some(1700), 96, "right", "standard", 999, 8)
            .expect("valid right clamped rect");
        assert_eq!(rr.x + rr.width, 1920 - 4);
    }
}
