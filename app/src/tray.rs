use crate::cross_translate::CrossTranslateConfig;
use crate::state::AppState;
use std::sync::atomic::Ordering;
use tauri::menu::{CheckMenuItem, MenuBuilder, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub const MENU_SHOW: &str = "show";
pub const MENU_TRANSLATE_CLIPBOARD: &str = "translate_clipboard";
pub const MENU_TOGGLE_CROSS_APP: &str = "toggle_cross_app";
pub const MENU_QUIT: &str = "quit";

pub fn show_main_window(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.main_in_tray.store(false, Ordering::Relaxed);
    }
    let app_for_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = app_for_main.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            #[cfg(target_os = "windows")]
            if let Ok(hwnd) = window.hwnd() {
                unsafe {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        BringWindowToTop, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
                        SW_SHOW,
                    };
                    let raw = hwnd.0 as _;
                    ShowWindow(raw, if IsIconic(raw) != 0 { SW_RESTORE } else { SW_SHOW });
                    BringWindowToTop(raw);
                    SetForegroundWindow(raw);
                }
            }
            let _ = window.set_focus();
        }
    });
}

pub fn setup_tray(
    app: &AppHandle,
    cross_app_enabled: bool,
) -> tauri::Result<CheckMenuItem<tauri::Wry>> {
    let show = MenuItem::with_id(app, MENU_SHOW, "显示主窗口", true, None::<&str>)?;
    let translate_clipboard = MenuItem::with_id(
        app,
        MENU_TRANSLATE_CLIPBOARD,
        "翻译剪贴板文字",
        true,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let toggle_cross_app = CheckMenuItem::with_id(
        app,
        MENU_TOGGLE_CROSS_APP,
        "跨软件划词翻译",
        true,
        cross_app_enabled,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "退出 ScholaRust", true, None::<&str>)?;

    let menu = MenuBuilder::new(app)
        .items(&[&show, &translate_clipboard, &sep1, &toggle_cross_app, &sep2, &quit])
        .build()?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("ScholaRust")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                show_main_window(tray.app_handle());
            }
            _ => {}
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_SHOW => show_main_window(app),
            MENU_TRANSLATE_CLIPBOARD => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.cross_translate.trigger_clipboard_translate();
                }
            }
            MENU_TOGGLE_CROSS_APP => {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let Some(state) = app_handle.try_state::<AppState>() else {
                        return;
                    };
                    let mut settings = state.settings.read().await.clone();
                    settings.cross_app_translate_enabled = !settings.cross_app_translate_enabled;
                    let settings = settings.sanitized();
                    if let Err(err) = settings.save(&state.data_dir.join("settings.json")) {
                        eprintln!("save settings from tray failed: {err}");
                        return;
                    }
                    let enabled = settings.cross_app_translate_enabled;
                    let config = CrossTranslateConfig::from_settings(&settings);
                    *state.settings.write().await = settings.clone();
                    state.cross_translate.reconfigure(config);
                    if let Ok(guard) = state.tray_cross_app_item.lock() {
                        if let Some(item) = guard.as_ref() {
                            let _ = item.set_checked(enabled);
                        }
                    }
                    let _ = app_handle.emit("settings-changed", &settings);
                });
            }
            MENU_QUIT => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.quitting.store(true, Ordering::SeqCst);
                    state.cross_translate.shutdown();
                }
                if let Some(popup) = app.get_webview_window("translate-popup") {
                    let _ = popup.hide();
                }
                app.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(toggle_cross_app)
}
