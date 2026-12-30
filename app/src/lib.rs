mod commands;
mod cross_translate;
mod layout;
mod model;
mod single_instance;
mod state;
mod tray;

use cross_translate::CrossTranslateConfig;
use model::{LocalLlmService, ModelManager};
use scholarust_core::Library;
use scholarust_plugin_host::{empty_doc_context, PluginHost};
use scholarust_translate::services::{google::GoogleService, mymemory::MyMemoryService, openai::OpenAIService};
use scholarust_translate::ServiceRegistry;
use state::{AppState, Settings};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};
use tokio::sync::{Mutex, RwLock};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_files = single_instance::extract_file_args(std::env::args());
    let Some(_instance_guard) = single_instance::try_acquire_or_forward(&initial_files) else {
        return;
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;

            let library = Library::load(data_dir.join("library.json"));
            // asset 作用域不随重启持久化，重新授权文库内所有文档，否则渲染失败
            for doc in &library.documents {
                if let Err(e) = app.asset_protocol_scope().allow_file(&doc.path) {
                    eprintln!("asset scope allow failed for {}: {e}", doc.path);
                }
            }
            let settings = Settings::load(&data_dir.join("settings.json"));
            let openai_config = Arc::new(RwLock::new(settings.to_openai_config()));
            let minimize_to_tray = Arc::new(AtomicBool::new(settings.close_behavior == "tray"));
            let main_in_tray = Arc::new(AtomicBool::new(false));
            let quitting = Arc::new(AtomicBool::new(false));
            let cross_translate =
                cross_translate::CrossTranslateController::new(Arc::clone(&main_in_tray));
            let initial_cross_cfg = CrossTranslateConfig::from_settings(&settings);
            let initial_cross_enabled = settings.cross_app_translate_enabled;

            let models_dir = model::resolve_models_dir(&data_dir);
            let model_manager = Arc::new(ModelManager::new(models_dir));

            // WebView zoom can persist from a previous session; reset it so a
            // maximized window renders at 100% instead of looking blown up.
            if let Some(window) = app.get_webview_window("main") {
                if let Err(err) = window.set_zoom(1.0) {
                    eprintln!("reset webview zoom failed: {err}");
                }
            }

            let mut registry = ServiceRegistry::new();
            registry.register(Arc::new(GoogleService::default()));
            registry.register(Arc::new(MyMemoryService::default()));
            registry.register(Arc::new(OpenAIService::new(openai_config.clone())));
            registry.register(Arc::new(LocalLlmService::new(model_manager.clone())));

            let plugin_docs = empty_doc_context();
            let plugin_host =
                PluginHost::load_dir_with_context(&data_dir.join("plugins"), plugin_docs.clone());
            let parsers = plugin_host.parsers.clone();
            let plugin_panels = plugin_host.panels.clone();
            let middlewares = plugin_host.middlewares.clone();
            for service in plugin_host.services {
                registry.register(service);
            }

            let tray_cross_app_item = match tray::setup_tray(app.handle(), initial_cross_enabled) {
                Ok(item) => Some(item),
                Err(err) => {
                    eprintln!("setup tray failed: {err}");
                    None
                }
            };

            app.manage(AppState {
                library: Mutex::new(library),
                registry: RwLock::new(registry),
                settings: RwLock::new(settings),
                openai_config,
                plugins: Mutex::new(plugin_host.plugins),
                parsers: Mutex::new(parsers),
                plugin_panels: Mutex::new(plugin_panels),
                middlewares: Mutex::new(middlewares),
                plugin_docs,
                data_dir,
                model: model_manager,
                pending_open_files: std::sync::Mutex::new(initial_files.clone()),
                minimize_to_tray,
                main_in_tray,
                quitting,
                tray_cross_app_item: std::sync::Mutex::new(tray_cross_app_item),
                cross_translate: Arc::clone(&cross_translate),
            });

            match cross_translate::ensure_popup_window(app.handle()) {
                Ok(popup_win) => cross_translate.register_popup_window(&popup_win),
                Err(err) => eprintln!("create translate popup window failed: {err}"),
            }
            cross_translate.start(app.handle().clone(), initial_cross_cfg);

            let ipc_handle = app.handle().clone();
            single_instance::start_ipc_listener(move |paths| {
                let has_paths = !paths.is_empty();
                if has_paths {
                    if let Some(state) = ipc_handle.try_state::<AppState>() {
                        if let Ok(mut queue) = state.pending_open_files.lock() {
                            for path in paths {
                                if !queue.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
                                    queue.push(path);
                                }
                            }
                        }
                    }
                }
                tray::show_main_window(&ipc_handle);
                if has_paths {
                    let _ = ipc_handle.emit_to("main", "open-files", ());
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let label = window.label();
                if label == cross_translate::POPUP_WINDOW_LABEL {
                    if let Some(state) = window.try_state::<AppState>() {
                        if !state.quitting.load(Ordering::SeqCst) {
                            api.prevent_close();
                            state.cross_translate.hide_popup();
                        }
                    } else {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                    return;
                }
                if label == "main" {
                    if let Some(state) = window.try_state::<AppState>() {
                        if !state.quitting.load(Ordering::SeqCst) {
                            if state.minimize_to_tray.load(Ordering::Relaxed) {
                                api.prevent_close();
                                state.main_in_tray.store(true, Ordering::Relaxed);
                                let _ = window.hide();
                            } else {
                                // Explicitly exit so the hidden translate-popup window
                                // never keeps the process alive without a main window.
                                state.quitting.store(true, Ordering::SeqCst);
                                state.cross_translate.shutdown();
                                window.app_handle().exit(0);
                            }
                        }
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_documents,
            commands::open_document,
            commands::remove_document,
            commands::get_content,
            commands::list_services,
            commands::get_settings,
            commands::set_settings,
            commands::translate_text,
            commands::translate_paragraphs,
            commands::list_plugins,
            commands::import_plugin,
            commands::set_plugin_enabled,
            commands::remove_plugin,
            commands::plugin_readme,
            commands::set_plugin_document,
            commands::parse_document,
            commands::inspect_plugin,
            commands::plugin_panel_content,
            commands::plugin_panel_action,
            commands::get_library,
            commands::create_collection,
            commands::rename_collection,
            commands::delete_collection,
            commands::update_document_meta,
            commands::list_notes,
            commands::add_note,
            commands::delete_note,
            commands::model_status,
            commands::start_model,
            commands::stop_model,
            commands::ocr_status,
            commands::start_ocr,
            commands::stop_ocr,
            commands::ocr_model_info,
            commands::ocr_image,
            commands::layout_model_info,
            commands::read_layout_model,
            commands::detect_layout,
            commands::read_document_image,
            commands::take_pending_files,
            commands::get_popup_payload,
            commands::expand_translate_popup,
            commands::hide_translate_popup,
            commands::set_popup_pinned,
            commands::set_popup_icon_hovered,
            commands::popup_start_dragging,
            commands::open_main_from_popup,
        ])
        .build(tauri::generate_context!())
        .expect("error while building scholarust");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.cross_translate.shutdown();
                let manager = state.model.clone();
                tauri::async_runtime::block_on(async {
                    manager.stop().await;
                    manager.stop_ocr().await;
                });
            }
        }
    });
}