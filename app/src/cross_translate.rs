use crate::state::Settings;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const POPUP_WINDOW_LABEL: &str = "translate-popup";
const ICON_LOGICAL_SIZE: f64 = 48.0;
const CARD_LOGICAL_W: f64 = 396.0;
const CARD_LOGICAL_H: f64 = 324.0;
const MAX_CAPTURE_CHARS: usize = 3000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossTranslateConfig {
    pub enabled: bool,
    pub mode: String,
    pub only_in_tray: bool,
    pub shortcut: String,
}

impl Default for CrossTranslateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: "icon".into(),
            only_in_tray: false,
            shortcut: "Alt+Q".into(),
        }
    }
}

impl CrossTranslateConfig {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            enabled: settings.cross_app_translate_enabled,
            mode: settings.cross_app_translate_mode.clone(),
            only_in_tray: settings.cross_app_translate_only_in_tray,
            shortcut: settings.cross_app_shortcut.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupPayload {
    pub seq: u64,
    /// `"icon"` for floating badge or `"card"` for expanded translation card.
    pub phase: String,
    pub text: String,
    pub pinned: bool,
    pub empty_notice: Option<String>,
}

impl Default for PopupPayload {
    fn default() -> Self {
        Self {
            seq: 0,
            phase: "card".into(),
            text: String::new(),
            pinned: false,
            empty_notice: None,
        }
    }
}

/// Parses a shortcut preset string into Win32 `(modifier_flags, virtual_key)`.
/// Uses Win32 modifier constants directly (`MOD_ALT=1`, `MOD_CONTROL=2`, `MOD_SHIFT=4`).
pub fn parse_shortcut(spec: &str) -> Option<(u32, u32)> {
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    match spec {
        "Alt+Q" => Some((MOD_ALT, b'Q' as u32)),
        "Alt+T" => Some((MOD_ALT, b'T' as u32)),
        "Ctrl+Alt+T" => Some((MOD_CONTROL | MOD_ALT, b'T' as u32)),
        "Ctrl+Shift+Y" => Some((MOD_CONTROL | MOD_SHIFT, b'Y' as u32)),
        _ => None,
    }
}

/// Computes a popup top-left position anchored near `(cursor_x, cursor_y)` and
/// strictly clamped within the active monitor work area.
#[allow(clippy::too_many_arguments)]
pub fn clamp_popup_position(
    cursor_x: i32,
    cursor_y: i32,
    width: i32,
    height: i32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    is_icon: bool,
) -> (i32, i32) {
    let margin = 8;
    let raw_x = if is_icon { cursor_x + 12 } else { cursor_x + 10 };
    let raw_y = if is_icon {
        let above = cursor_y - height - 6;
        if above < work_top + margin {
            cursor_y + 18
        } else {
            above
        }
    } else {
        let below = cursor_y + 16;
        if below + height > work_bottom - margin {
            cursor_y - height - 10
        } else {
            below
        }
    };

    let min_x = work_left + margin;
    let max_x = (work_right - width - margin).max(min_x);
    let min_y = work_top + margin;
    let max_y = (work_bottom - height - margin).max(min_y);
    (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

pub fn ensure_popup_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window(POPUP_WINDOW_LABEL) {
        return Ok(existing);
    }
    let window = WebviewWindowBuilder::new(
        app,
        POPUP_WINDOW_LABEL,
        WebviewUrl::App("index.html?window=translate-popup".into()),
    )
    .title("ScholaRust 翻译")
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .transparent(true)
    .shadow(false)
    .visible(false)
    .focused(false)
    .inner_size(ICON_LOGICAL_SIZE, ICON_LOGICAL_SIZE)
    .build()?;
    let _ = window.set_zoom(1.0);
    Ok(window)
}

#[derive(Default)]
struct SharedState {
    config: CrossTranslateConfig,
    payload: PopupPayload,
    anchor: (i32, i32),
}

pub struct CrossTranslateController {
    shared: Mutex<SharedState>,
    seq: AtomicU64,
    popup_visible: AtomicBool,
    popup_is_icon: AtomicBool,
    popup_pinned: AtomicBool,
    icon_hovered: AtomicBool,
    hook_thread_id: AtomicU32,
    popup_hwnd: AtomicUsize,
    app_handle: Mutex<Option<AppHandle>>,
    main_in_tray: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    tx: Mutex<Option<std::sync::mpsc::SyncSender<TriggerEvent>>>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy)]
enum TriggerEvent {
    MouseSelection { x: i32, y: i32 },
    Hotkey,
    ClipboardTranslate,
    OutsideClickCheck { x: i32, y: i32 },
    HideIcon,
    Shutdown,
}

impl CrossTranslateController {
    pub fn new(main_in_tray: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            shared: Mutex::new(SharedState::default()),
            seq: AtomicU64::new(0),
            popup_visible: AtomicBool::new(false),
            popup_is_icon: AtomicBool::new(false),
            popup_pinned: AtomicBool::new(false),
            icon_hovered: AtomicBool::new(false),
            hook_thread_id: AtomicU32::new(0),
            popup_hwnd: AtomicUsize::new(0),
            app_handle: Mutex::new(None),
            main_in_tray,
            #[cfg(target_os = "windows")]
            tx: Mutex::new(None),
        })
    }

    pub fn start(self: &Arc<Self>, app: AppHandle, initial_config: CrossTranslateConfig) {
        if let Ok(mut guard) = self.app_handle.lock() {
            *guard = Some(app.clone());
        }
        if let Ok(mut shared) = self.shared.lock() {
            shared.config = initial_config;
        }
        if let Some(win) = app.get_webview_window(POPUP_WINDOW_LABEL) {
            self.register_popup_window(&win);
        }
        #[cfg(target_os = "windows")]
        win::start_threads(Arc::clone(self));
    }

    pub fn register_popup_window(&self, window: &tauri::WebviewWindow) {
        #[cfg(target_os = "windows")]
        {
            if let Ok(hwnd) = window.hwnd() {
                self.popup_hwnd.store(hwnd.0 as usize, Ordering::Release);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = window;
    }

    pub fn reconfigure(&self, config: CrossTranslateConfig) {
        let enabled = config.enabled;
        if let Ok(mut shared) = self.shared.lock() {
            shared.config = config;
        }
        if !enabled {
            self.hide_popup();
        }
        #[cfg(target_os = "windows")]
        win::post_reconfigure(self.hook_thread_id.load(Ordering::Acquire));
    }

    pub fn shutdown(&self) {
        self.hide_popup();
        #[cfg(target_os = "windows")]
        {
            win::post_quit(self.hook_thread_id.load(Ordering::Acquire));
            if let Ok(guard) = self.tx.lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.try_send(TriggerEvent::Shutdown);
                }
            }
        }
    }

    pub fn payload_snapshot(&self) -> PopupPayload {
        self.shared
            .lock()
            .map(|s| s.payload.clone())
            .unwrap_or_default()
    }

    pub fn set_icon_hovered(&self, hovered: bool) {
        self.icon_hovered.store(hovered, Ordering::Relaxed);
    }

    pub fn set_pinned(&self, pinned: bool) -> bool {
        self.popup_pinned.store(pinned, Ordering::Relaxed);
        let payload = if let Ok(mut shared) = self.shared.lock() {
            shared.payload.pinned = pinned;
            Some(shared.payload.clone())
        } else {
            None
        };
        if let (Some(app), Some(payload)) = (self.get_app(), payload) {
            let _ = app.emit_to(POPUP_WINDOW_LABEL, "popup-update", &payload);
        }
        pinned
    }

    pub fn hide_popup(&self) {
        self.popup_visible.store(false, Ordering::Relaxed);
        self.popup_is_icon.store(false, Ordering::Relaxed);
        self.popup_pinned.store(false, Ordering::Relaxed);
        self.icon_hovered.store(false, Ordering::Relaxed);
        if let Ok(mut shared) = self.shared.lock() {
            shared.payload.pinned = false;
        }
        let cached_hwnd = self.popup_hwnd.load(Ordering::Acquire);
        if let Some(app) = self.get_app() {
            let app_for_main = app.clone();
            let _ = app.run_on_main_thread(move || {
                #[cfg(target_os = "windows")]
                if cached_hwnd != 0 {
                    win::hide_window(cached_hwnd as _);
                }
                if let Some(win) = app_for_main.get_webview_window(POPUP_WINDOW_LABEL) {
                    #[cfg(target_os = "windows")]
                    if let Ok(hwnd) = win.hwnd() {
                        win::hide_window(hwnd.0 as _);
                    }
                    let _ = win.hide();
                }
            });
        }
    }

    pub fn expand_to_card(self: &Arc<Self>) {
        let Some(app) = self.get_app() else {
            return;
        };
        let (anchor, payload) = {
            let Ok(mut shared) = self.shared.lock() else {
                return;
            };
            shared.payload.phase = "card".into();
            shared.payload.empty_notice = None;
            (shared.anchor, shared.payload.clone())
        };
        self.popup_is_icon.store(false, Ordering::Relaxed);
        self.icon_hovered.store(false, Ordering::Relaxed);
        self.show_popup_window(&app, anchor.0, anchor.1, false, true);
        let _ = app.emit_to(POPUP_WINDOW_LABEL, "popup-update", &payload);
    }

    pub fn trigger_clipboard_translate(&self) {
        #[cfg(target_os = "windows")]
        {
            if let Ok(guard) = self.tx.lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.try_send(TriggerEvent::ClipboardTranslate);
                }
            }
        }
    }

    fn get_app(&self) -> Option<AppHandle> {
        self.app_handle.lock().ok().and_then(|g| g.clone())
    }

    fn config_snapshot(&self) -> CrossTranslateConfig {
        self.shared
            .lock()
            .map(|s| s.config.clone())
            .unwrap_or_default()
    }

    fn present(self: &Arc<Self>, phase: &str, text: String, x: i32, y: i32, empty_notice: Option<String>, activate: bool) {
        let Some(app) = self.get_app() else {
            return;
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let is_icon = phase == "icon";
        let pinned = if is_icon {
            false
        } else {
            self.popup_pinned.load(Ordering::Relaxed)
        };
        let payload = PopupPayload {
            seq,
            phase: phase.into(),
            text,
            pinned,
            empty_notice,
        };
        if let Ok(mut shared) = self.shared.lock() {
            shared.anchor = (x, y);
            shared.payload = payload.clone();
        }
        self.popup_visible.store(true, Ordering::Relaxed);
        self.popup_is_icon.store(is_icon, Ordering::Relaxed);
        self.icon_hovered.store(false, Ordering::Relaxed);
        if is_icon {
            self.popup_pinned.store(false, Ordering::Relaxed);
        }

        self.show_popup_window(&app, x, y, is_icon, activate);
        let _ = app.emit_to(POPUP_WINDOW_LABEL, "popup-update", &payload);

        if is_icon {
            let controller = Arc::clone(self);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(4000));
                loop {
                    if controller.seq.load(Ordering::Relaxed) != seq {
                        return;
                    }
                    if !controller.popup_is_icon.load(Ordering::Relaxed) {
                        return;
                    }
                    if !controller.icon_hovered.load(Ordering::Relaxed) {
                        controller.hide_popup();
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
        }
    }

    fn show_popup_window(
        self: &Arc<Self>,
        app: &AppHandle,
        cursor_x: i32,
        cursor_y: i32,
        is_icon: bool,
        activate: bool,
    ) {
        let controller = Arc::clone(self);
        let app_for_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Ok(window) = ensure_popup_window(&app_for_main) else {
                return;
            };
            controller.register_popup_window(&window);
            #[cfg(target_os = "windows")]
            {
                if let Ok(hwnd) = window.hwnd() {
                    win::position_and_show(
                        hwnd.0 as _,
                        cursor_x,
                        cursor_y,
                        if is_icon { ICON_LOGICAL_SIZE } else { CARD_LOGICAL_W },
                        if is_icon { ICON_LOGICAL_SIZE } else { CARD_LOGICAL_H },
                        is_icon,
                        activate,
                    );
                    return;
                }
            }
            let _ = window.set_size(tauri::LogicalSize::new(
                if is_icon { ICON_LOGICAL_SIZE } else { CARD_LOGICAL_W },
                if is_icon { ICON_LOGICAL_SIZE } else { CARD_LOGICAL_H },
            ));
            let _ = window.show();
            if activate {
                let _ = window.set_focus();
            }
        });
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::ptr::null_mut;
    use std::sync::atomic::AtomicI32;
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0,
        INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_NOREPEAT, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CallNextHookEx, GetClassNameW, GetCursorPos, GetForegroundWindow,
        GetMessageW, GetWindowRect, GetWindowThreadProcessId, PostThreadMessageW,
        SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx,
        HHOOK, HWND_TOPMOST, MSG, MSLLHOOKSTRUCT, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
        SW_SHOWNOACTIVATE, WH_MOUSE_LL, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL,
        WM_QUIT, WM_RBUTTONDOWN, WM_USER,
    };

    const CF_UNICODETEXT: u32 = 13;
    const WM_APP_RECONFIGURE: u32 = WM_USER + 0x201;
    const HOTKEY_ID: i32 = 0x5352;

    static HOOK_TX: Mutex<Option<mpsc::SyncSender<TriggerEvent>>> = Mutex::new(None);
    static HOOK_CONTROLLER: Mutex<Option<Arc<CrossTranslateController>>> = Mutex::new(None);
    static DOWN_X: AtomicI32 = AtomicI32::new(0);
    static DOWN_Y: AtomicI32 = AtomicI32::new(0);
    static DOWN_MS: AtomicU64 = AtomicU64::new(0);
    static PREV_UP_X: AtomicI32 = AtomicI32::new(0);
    static PREV_UP_Y: AtomicI32 = AtomicI32::new(0);
    static PREV_UP_MS: AtomicU64 = AtomicU64::new(0);

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    pub fn post_reconfigure(thread_id: u32) {
        if thread_id != 0 {
            unsafe {
                PostThreadMessageW(thread_id, WM_APP_RECONFIGURE, 0, 0);
            }
        }
    }

    pub fn post_quit(thread_id: u32) {
        if thread_id != 0 {
            unsafe {
                PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
            }
        }
    }

    pub fn hide_window(hwnd: HWND) {
        if !hwnd.is_null() {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn position_and_show(
        hwnd: HWND,
        cursor_x: i32,
        cursor_y: i32,
        logical_w: f64,
        logical_h: f64,
        is_icon: bool,
        activate: bool,
    ) {
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi > 0 { dpi as f64 / 96.0 } else { 1.0 };
            let phys_w = (logical_w * scale).round() as i32;
            let phys_h = (logical_h * scale).round() as i32;

            let pt = POINT { x: cursor_x, y: cursor_y };
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            let (wl, wt, wr, wb) = if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
                (
                    info.rcWork.left,
                    info.rcWork.top,
                    info.rcWork.right,
                    info.rcWork.bottom,
                )
            } else {
                (0, 0, 1920, 1080)
            };
            let (x, y) = clamp_popup_position(cursor_x, cursor_y, phys_w, phys_h, wl, wt, wr, wb, is_icon);

            let flags = if activate {
                SWP_SHOWWINDOW
            } else {
                SWP_NOACTIVATE | SWP_SHOWWINDOW
            };
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, phys_w, phys_h, flags);
            if activate {
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
            } else {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn start_threads(controller: Arc<CrossTranslateController>) {
        let (tx, rx) = mpsc::sync_channel::<TriggerEvent>(32);
        if let Ok(mut guard) = controller.tx.lock() {
            *guard = Some(tx.clone());
        }
        if let Ok(mut guard) = HOOK_TX.lock() {
            *guard = Some(tx.clone());
        }
        if let Ok(mut guard) = HOOK_CONTROLLER.lock() {
            *guard = Some(Arc::clone(&controller));
        }

        let worker_controller = Arc::clone(&controller);
        std::thread::Builder::new()
            .name("scholarust-xlat-worker".into())
            .spawn(move || worker_loop(worker_controller, rx))
            .ok();

        let hook_controller = Arc::clone(&controller);
        std::thread::Builder::new()
            .name("scholarust-xlat-hook".into())
            .spawn(move || hook_loop(hook_controller, tx))
            .ok();
    }

    fn hook_loop(controller: Arc<CrossTranslateController>, tx: mpsc::SyncSender<TriggerEvent>) {
        let tid = unsafe { GetCurrentThreadId() };
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // Ensure message queue exists before exposing thread id.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PeekMessageW(&mut msg, null_mut(), 0, 0, 0);
        }
        controller.hook_thread_id.store(tid, Ordering::Release);

        let mut hook: HHOOK = null_mut();
        let mut hotkey_registered = false;

        let apply_config = |hook: &mut HHOOK, hotkey_registered: &mut bool| {
            if !hook.is_null() {
                unsafe {
                    UnhookWindowsHookEx(*hook);
                }
                *hook = null_mut();
            }
            if *hotkey_registered {
                unsafe {
                    UnregisterHotKey(null_mut(), HOTKEY_ID);
                }
                *hotkey_registered = false;
            }
            let cfg = controller.config_snapshot();
            if !cfg.enabled {
                return;
            }
            if let Some((mods, vk)) = parse_shortcut(&cfg.shortcut) {
                let ok = unsafe { RegisterHotKey(null_mut(), HOTKEY_ID, mods | MOD_NOREPEAT, vk) };
                if ok != 0 {
                    *hotkey_registered = true;
                } else {
                    eprintln!("RegisterHotKey({}) failed", cfg.shortcut);
                }
            }
            if cfg.mode == "icon" || cfg.mode == "auto" {
                let h = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), null_mut(), 0) };
                if !h.is_null() {
                    *hook = h;
                } else {
                    eprintln!("SetWindowsHookExW(WH_MOUSE_LL) failed");
                }
            }
        };

        apply_config(&mut hook, &mut hotkey_registered);

        loop {
            let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }
            match msg.message {
                WM_APP_RECONFIGURE => apply_config(&mut hook, &mut hotkey_registered),
                WM_HOTKEY => {
                    let _ = tx.try_send(TriggerEvent::Hotkey);
                }
                _ => {}
            }
        }

        if !hook.is_null() {
            unsafe {
                UnhookWindowsHookEx(hook);
            }
        }
        if hotkey_registered {
            unsafe {
                UnregisterHotKey(null_mut(), HOTKEY_ID);
            }
        }
        controller.hook_thread_id.store(0, Ordering::Release);
    }

    /// Low-level mouse hook callback: strictly lock-free / non-blocking (<1ms).
    unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam as *const MSLLHOOKSTRUCT);
            let x = info.pt.x;
            let y = info.pt.y;
            let msg = wparam as u32;
            match msg {
                WM_LBUTTONDOWN => {
                    DOWN_X.store(x, Ordering::Relaxed);
                    DOWN_Y.store(y, Ordering::Relaxed);
                    DOWN_MS.store(now_ms(), Ordering::Relaxed);
                    if let Ok(guard) = HOOK_CONTROLLER.try_lock() {
                        if let Some(ctrl) = guard.as_ref() {
                            if ctrl.popup_visible.load(Ordering::Relaxed)
                                && !ctrl.popup_pinned.load(Ordering::Relaxed)
                            {
                                if let Ok(txg) = HOOK_TX.try_lock() {
                                    if let Some(tx) = txg.as_ref() {
                                        let _ = tx.try_send(TriggerEvent::OutsideClickCheck { x, y });
                                    }
                                }
                            }
                        }
                    }
                }
                WM_LBUTTONUP => {
                    let up_ms = now_ms();
                    let dx = x - DOWN_X.load(Ordering::Relaxed);
                    let dy = y - DOWN_Y.load(Ordering::Relaxed);
                    let elapsed = up_ms.saturating_sub(DOWN_MS.load(Ordering::Relaxed));
                    let is_drag = (dx.abs() >= 12 || dy.abs() >= 12)
                        && (80..=8000).contains(&elapsed);

                    let prev_ms = PREV_UP_MS.swap(up_ms, Ordering::Relaxed);
                    let prev_x = PREV_UP_X.swap(x, Ordering::Relaxed);
                    let prev_y = PREV_UP_Y.swap(y, Ordering::Relaxed);
                    let is_double_click = !is_drag
                        && prev_ms > 0
                        && up_ms.saturating_sub(prev_ms) <= 450
                        && (x - prev_x).abs() <= 6
                        && (y - prev_y).abs() <= 6;

                    if is_drag || is_double_click {
                        if let Ok(txg) = HOOK_TX.try_lock() {
                            if let Some(tx) = txg.as_ref() {
                                let _ = tx.try_send(TriggerEvent::MouseSelection { x, y });
                            }
                        }
                    }
                }
                WM_RBUTTONDOWN | WM_MOUSEWHEEL => {
                    if let Ok(guard) = HOOK_CONTROLLER.try_lock() {
                        if let Some(ctrl) = guard.as_ref() {
                            if ctrl.popup_is_icon.load(Ordering::Relaxed) {
                                if let Ok(txg) = HOOK_TX.try_lock() {
                                    if let Some(tx) = txg.as_ref() {
                                        let _ = tx.try_send(TriggerEvent::HideIcon);
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    fn is_ignored_foreground() -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return true;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, &mut pid);
            if pid == std::process::id() {
                return true;
            }
            let mut class_buf = [0u16; 128];
            let len = GetClassNameW(fg, class_buf.as_mut_ptr(), class_buf.len() as i32);
            if len > 0 {
                let name = String::from_utf16_lossy(&class_buf[..len as usize]);
                if matches!(
                    name.as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                ) {
                    return true;
                }
            }
        }
        false
    }

    fn cursor_pos() -> (i32, i32) {
        let mut pt = POINT { x: 0, y: 0 };
        unsafe {
            GetCursorPos(&mut pt);
        }
        (pt.x, pt.y)
    }

    fn is_point_inside_popup(controller: &CrossTranslateController, x: i32, y: i32) -> bool {
        let raw = controller.popup_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return false;
        }
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetWindowRect(raw as _, &mut rect) } == 0 {
            return false;
        }
        x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
    }

    fn open_clipboard_retry() -> bool {
        for _ in 0..8 {
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        false
    }

    fn read_clipboard_text() -> Option<String> {
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
            return None;
        }
        if !open_clipboard_retry() {
            return None;
        }
        let result = unsafe {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                None
            } else {
                let ptr = GlobalLock(handle as _) as *const u16;
                if ptr.is_null() {
                    None
                } else {
                    let mut len = 0usize;
                    while len < 128 * 1024 && *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    GlobalUnlock(handle as _);
                    Some(text)
                }
            }
        };
        unsafe {
            CloseClipboard();
        }
        result
    }

    fn write_clipboard_text(text: &str) {
        if !open_clipboard_retry() {
            return;
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if !hmem.is_null() {
                let dst = GlobalLock(hmem) as *mut u16;
                if !dst.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                    GlobalUnlock(hmem);
                    if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                        GlobalFree(hmem);
                    }
                } else {
                    GlobalFree(hmem);
                }
            }
            CloseClipboard();
        }
    }

    fn wait_modifiers_released() {
        let deadline = Instant::now() + Duration::from_millis(350);
        while Instant::now() < deadline {
            let alt = unsafe { GetAsyncKeyState(VK_MENU as i32) } < 0;
            let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0;
            let shift = unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0;
            if !alt && !ctrl && !shift {
                return;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    fn send_ctrl_c() {
        let make_key = |vk: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [
            make_key(VK_CONTROL, false),
            make_key(b'C' as u16, false),
            make_key(b'C' as u16, true),
            make_key(VK_CONTROL, true),
        ];
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn capture_selection_via_clipboard() -> Option<String> {
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        let backup = read_clipboard_text();
        send_ctrl_c();

        let deadline = Instant::now() + Duration::from_millis(240);
        let mut changed = false;
        while Instant::now() < deadline {
            if unsafe { GetClipboardSequenceNumber() } != seq_before {
                changed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !changed {
            return None;
        }
        let captured = read_clipboard_text();
        if let Some(prev) = backup {
            // Brief yield so the app finishes its own clipboard bookkeeping before restoring.
            std::thread::sleep(Duration::from_millis(20));
            write_clipboard_text(&prev);
        }
        captured
    }

    fn worker_loop(controller: Arc<CrossTranslateController>, rx: mpsc::Receiver<TriggerEvent>) {
        let mut last_capture: Option<(String, Instant)> = None;
        for event in rx {
            match event {
                TriggerEvent::Shutdown => break,
                TriggerEvent::OutsideClickCheck { x, y } => {
                    if controller.popup_visible.load(Ordering::Relaxed)
                        && !controller.popup_pinned.load(Ordering::Relaxed)
                        && !is_point_inside_popup(&controller, x, y)
                    {
                        controller.hide_popup();
                    }
                }
                TriggerEvent::HideIcon => {
                    if controller.popup_is_icon.load(Ordering::Relaxed)
                        && !controller.icon_hovered.load(Ordering::Relaxed)
                    {
                        controller.hide_popup();
                    }
                }
                TriggerEvent::ClipboardTranslate => {
                    let (x, y) = cursor_pos();
                    match read_clipboard_text().map(|t| t.trim().to_string()) {
                        Some(text) if !text.is_empty() => {
                            let text = truncate_chars(&text, MAX_CAPTURE_CHARS);
                            controller.present("card", text, x, y, None, true);
                        }
                        _ => {
                            controller.present(
                                "card",
                                String::new(),
                                x,
                                y,
                                Some("剪贴板中暂无可翻译的文字".into()),
                                true,
                            );
                        }
                    }
                }
                TriggerEvent::MouseSelection { x, y } => {
                    let cfg = controller.config_snapshot();
                    if !cfg.enabled || (cfg.mode != "icon" && cfg.mode != "auto") {
                        continue;
                    }
                    if cfg.only_in_tray && !controller.main_in_tray.load(Ordering::Relaxed) {
                        continue;
                    }
                    if is_ignored_foreground() {
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(55));
                    let Some(raw) = capture_selection_via_clipboard() else {
                        continue;
                    };
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let text = truncate_chars(trimmed, MAX_CAPTURE_CHARS);
                    if let Some((prev, at)) = &last_capture {
                        if prev == &text && at.elapsed() < Duration::from_millis(600) {
                            continue;
                        }
                    }
                    last_capture = Some((text.clone(), Instant::now()));
                    if cfg.mode == "icon" {
                        controller.present("icon", text, x, y, None, false);
                    } else {
                        controller.present("card", text, x, y, None, false);
                    }
                }
                TriggerEvent::Hotkey => {
                    let cfg = controller.config_snapshot();
                    if !cfg.enabled {
                        continue;
                    }
                    if cfg.only_in_tray && !controller.main_in_tray.load(Ordering::Relaxed) {
                        continue;
                    }
                    if is_ignored_foreground() {
                        continue;
                    }
                    wait_modifiers_released();
                    let (x, y) = cursor_pos();
                    match capture_selection_via_clipboard().map(|t| t.trim().to_string()) {
                        Some(text) if !text.is_empty() => {
                            let text = truncate_chars(&text, MAX_CAPTURE_CHARS);
                            last_capture = Some((text.clone(), Instant::now()));
                            controller.present("card", text, x, y, None, true);
                        }
                        _ => {
                            controller.present(
                                "card",
                                String::new(),
                                x,
                                y,
                                Some("未检测到选中文字，请先选中文字后再按快捷键".into()),
                                true,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_shortcut_maps_supported_presets() {
        assert_eq!(parse_shortcut("Alt+Q"), Some((1, b'Q' as u32)));
        assert_eq!(parse_shortcut("Alt+T"), Some((1, b'T' as u32)));
        assert_eq!(parse_shortcut("Ctrl+Alt+T"), Some((3, b'T' as u32)));
        assert_eq!(parse_shortcut("Ctrl+Shift+Y"), Some((6, b'Y' as u32)));
        assert_eq!(parse_shortcut("none"), None);
        assert_eq!(parse_shortcut("Unknown"), None);
    }

    #[test]
    fn clamp_popup_position_keeps_inside_work_area() {
        // Right/bottom edge overflow on primary monitor
        let (x, y) = clamp_popup_position(1910, 1070, 400, 320, 0, 0, 1920, 1080, false);
        assert!(x <= 1920 - 400 - 8);
        assert!(y <= 1080 - 320 - 8);

        // Top edge flip for icon
        let (_ix, iy) = clamp_popup_position(200, 10, 48, 48, 0, 0, 1920, 1080, true);
        assert!(iy >= 18);

        // Secondary monitor with negative origin
        let (sx, sy) = clamp_popup_position(-1915, 20, 400, 320, -1920, 0, 0, 1080, false);
        assert!(sx >= -1920 + 8);
        assert!(sx <= -400 - 8);
        assert!(sy >= 8);
    }

    #[test]
    fn truncate_chars_preserves_utf8_boundaries() {
        let s = "你好世界测试";
        assert_eq!(truncate_chars(s, 3), "你好世");
        assert_eq!(truncate_chars(s, 10), s);
    }
}
