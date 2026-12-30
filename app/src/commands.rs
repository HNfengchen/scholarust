use crate::cross_translate::{CrossTranslateConfig, PopupPayload};
use crate::state::{AppState, Settings};
use scholarust_core::{markdown, DocumentInfo, DocumentKind};
use scholarust_plugin_host::{
    claims_magic, DocSnapshot, LoadedParser, PanelActionResponse, PanelFieldKind, PanelKeyValue,
    PanelScalar, PanelSection, ParsedDocument, ParserContribution, PluginHost, PluginInfo,
    PluginPreview, MAX_DOC_BLOCKS, MAX_DOC_TEXT_BYTES,
};
use scholarust_translate::{ServiceInfo, TranslateResult};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn read_head(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0u8; max];
    let mut read = 0usize;
    while read < max {
        let count = file.read(&mut buffer[read..])?;
        if count == 0 {
            break;
        }
        read += count;
    }
    buffer.truncate(read);
    Ok(buffer)
}

/// Finds an enabled parser whose magic signature matches the file header.
async fn magic_parser(state: &AppState, path: &Path) -> Option<(LoadedParser, String)> {
    let head = read_head(path, 64).ok()?;
    if head.is_empty() {
        return None;
    }
    let parsers = state.parsers.lock().await;
    parsers
        .iter()
        .find(|parser| claims_magic(&parser.claims, &head))
        .map(|parser| {
            let extension = parser
                .claims
                .iter()
                .flat_map(|claim| claim.extensions.iter())
                .next()
                .cloned()
                .unwrap_or_default();
            (parser.clone(), extension)
        })
}

async fn extension_conflicts_for(
    state: &AppState,
    name: &str,
    candidate: &[ParserContribution],
) -> Vec<String> {
    let parsers = state.parsers.lock().await;
    let mut conflicts: Vec<String> = Vec::new();
    for claim in candidate {
        for extension in &claim.extensions {
            if let Some(other) = parsers
                .iter()
                .find(|parser| parser.info.name != name && parser.claims_extension(extension))
            {
                let message = format!(".{extension} 已被插件「{}」使用", other.info.name);
                if !conflicts.contains(&message) {
                    conflicts.push(message);
                }
            }
        }
    }
    conflicts
}

#[tauri::command]
pub async fn list_documents(state: State<'_, AppState>) -> Result<Vec<DocumentInfo>, String> {
    Ok(state.library.lock().await.documents.clone())
}

#[tauri::command]
pub async fn open_document(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<DocumentInfo, String> {
    let source = Path::new(&path);
    let doc = match DocumentInfo::from_path(source) {
        Ok(doc) => doc,
        Err(builtin_error) => {
            let extension = source
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let supported = if extension.is_empty() {
                false
            } else {
                state
                    .parsers
                    .lock()
                    .await
                    .iter()
                    .any(|parser| parser.claims_extension(&extension))
            };
            let kind = if supported {
                DocumentKind::Custom(extension)
            } else if let Some((_, parser_extension)) = magic_parser(state.inner(), source).await {
                DocumentKind::Custom(parser_extension)
            } else {
                return Err(builtin_error.to_string());
            };
            DocumentInfo::from_path_with_kind(source, kind).map_err(err)?
        }
    };
    app.asset_protocol_scope()
        .allow_file(&doc.path)
        .map_err(err)?;
    let mut library = state.library.lock().await;
    let doc = library.add(doc);
    library.save().map_err(err)?;
    Ok(doc)
}

#[tauri::command]
pub async fn remove_document(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let mut library = state.library.lock().await;
    library.remove(&id);
    library.save().map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentPayload {
    pub kind: scholarust_core::DocumentKind,
    pub html: Option<String>,
    /// The untouched source text, for showing Markdown / plain text verbatim.
    pub raw: Option<String>,
    pub path: String,
}

#[tauri::command]
pub async fn get_content(
    state: State<'_, AppState>,
    id: String,
) -> Result<ContentPayload, String> {
    let library = state.library.lock().await;
    let doc = library
        .get(&id)
        .ok_or_else(|| format!("document not found: {id}"))?;
    let (html, raw) = match doc.kind {
        scholarust_core::DocumentKind::Markdown => {
            let source = std::fs::read_to_string(&doc.path).map_err(err)?;
            (Some(markdown::render_markdown(&source)), Some(source))
        }
        scholarust_core::DocumentKind::Text => {
            let source = std::fs::read_to_string(&doc.path).map_err(err)?;
            (Some(markdown::render_text(&source)), Some(source))
        }
        _ => (None, None),
    };
    Ok(ContentPayload {
        kind: doc.kind.clone(),
        html,
        raw,
        path: doc.path.clone(),
    })
}

#[tauri::command]
pub async fn list_services(state: State<'_, AppState>) -> Result<Vec<ServiceInfo>, String> {
    Ok(state.registry.read().await.list())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    Ok(state.settings.read().await.clone())
}

#[tauri::command]
pub async fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<(), String> {
    let settings = settings.sanitized();
    settings
        .save(&state.data_dir.join("settings.json"))
        .map_err(err)?;
    state
        .minimize_to_tray
        .store(settings.close_behavior == "tray", Ordering::Relaxed);
    if let Ok(guard) = state.tray_cross_app_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_checked(settings.cross_app_translate_enabled);
        }
    }
    state
        .cross_translate
        .reconfigure(CrossTranslateConfig::from_settings(&settings));
    *state.openai_config.write().await = settings.to_openai_config();
    *state.settings.write().await = settings.clone();
    let _ = app.emit("settings-changed", &settings);
    Ok(())
}

/// Applies enabled middleware plugins (e.g. terminology cleanup) to results,
/// keeping the primary service's text whenever a middleware fails.
async fn apply_middlewares(
    state: &AppState,
    results: Vec<TranslateResult>,
    target: &str,
) -> Vec<TranslateResult> {
    let middlewares = state.middlewares.lock().await.clone();
    if middlewares.is_empty() {
        return results;
    }
    let mut out = Vec::with_capacity(results.len());
    for mut result in results {
        if result.error.is_none() {
            for middleware in &middlewares {
                match middleware.apply(&result.result, target).await {
                    Ok(rewritten) => result.result = rewritten,
                    Err(err) => eprintln!("middleware {} failed: {err}", middleware.info.name),
                }
            }
        }
        out.push(result);
    }
    out
}

#[tauri::command]
pub async fn translate_text(
    state: State<'_, AppState>,
    text: String,
    service: Option<String>,
    target: Option<String>,
) -> Result<TranslateResult, String> {
    let settings = state.settings.read().await;
    let service = service.unwrap_or_else(|| settings.service.clone());
    let target = target.unwrap_or_else(|| settings.target_lang.clone());
    drop(settings);
    let result = state
        .registry
        .read()
        .await
        .translate_one(text, Some(&service), &target)
        .await;
    Ok(apply_middlewares(state.inner(), vec![result], &target)
        .await
        .remove(0))
}

#[tauri::command]
pub async fn translate_paragraphs(
    state: State<'_, AppState>,
    paragraphs: Vec<String>,
    service: Option<String>,
    target: Option<String>,
) -> Result<Vec<TranslateResult>, String> {
    let settings = state.settings.read().await;
    let service = service.unwrap_or_else(|| settings.service.clone());
    let target = target.unwrap_or_else(|| settings.target_lang.clone());
    drop(settings);
    let results = state
        .registry
        .read()
        .await
        .translate_paragraphs(paragraphs, Some(&service), &target)
        .await;
    Ok(apply_middlewares(state.inner(), results, &target).await)
}

#[tauri::command]
pub async fn list_plugins(state: State<'_, AppState>) -> Result<Vec<PluginInfo>, String> {
    Ok(state.plugins.lock().await.clone())
}

#[tauri::command]
pub fn inspect_plugin(state: State<'_, AppState>, path: String) -> Result<PluginPreview, String> {
    PluginHost::inspect_zip(Path::new(&path), &state.data_dir.join("plugins")).map_err(err)
}

#[tauri::command]
pub async fn import_plugin(
    state: State<'_, AppState>,
    path: String,
) -> Result<PluginInfo, String> {
    let plugins_dir = state.data_dir.join("plugins");
    let info = PluginHost::install_zip(Path::new(&path), &plugins_dir).map_err(err)?;
    // Drop whatever the previous version registered so an upgrade swaps
    // cleanly, including packages that arrive disabled.
    let service_id = format!("plugin:{}", info.name);
    state.registry.write().await.unregister(&service_id);
    state.parsers.lock().await.retain(|parser| parser.info.name != info.name);
    state.plugin_panels.lock().await.retain(|panel| panel.info.name != info.name);
    state.middlewares.lock().await.retain(|middleware| middleware.info.name != info.name);
    if info.enabled {
        let loaded = PluginHost::load_plugin(
            &plugins_dir.join(&info.name),
            state.plugin_docs.clone(),
        )
        .map_err(err)?;
        if let Some(service) = loaded.service {
            state.registry.write().await.register(service);
        }
        if let Some(parser) = loaded.parser {
            state.parsers.lock().await.push(parser);
        }
        if let Some(panel) = loaded.panel {
            state.plugin_panels.lock().await.push(panel);
        }
        if let Some(middleware) = loaded.middleware {
            state.middlewares.lock().await.push(middleware);
        }
    } else {
        release_plugin_service(&state, &service_id).await?;
    }
    let mut plugins = state.plugins.lock().await;
    plugins.retain(|p| p.name != info.name);
    plugins.push(info.clone());
    Ok(info)
}

#[tauri::command]
pub async fn plugin_panel_content(
    state: State<'_, AppState>,
    name: String,
    panel_id: String,
) -> Result<Vec<PanelSection>, String> {
    let panel = {
        let panels = state.plugin_panels.lock().await;
        panels
            .iter()
            .find(|panel| panel.info.name == name)
            .cloned()
    }
    .ok_or_else(|| format!("插件「{name}」未启用或没有动态面板"))?;
    panel.sections(&panel_id).await.map_err(err)
}

/// Runs a button/form action inside a plugin panel. The plugin answers with
/// declarative sections, so the host never renders plugin HTML.
#[tauri::command]
pub async fn plugin_panel_action(
    state: State<'_, AppState>,
    name: String,
    panel_id: String,
    action_id: String,
    values: Option<serde_json::Value>,
) -> Result<PanelActionResponse, String> {
    let panel = {
        let panels = state.plugin_panels.lock().await;
        panels
            .iter()
            .find(|panel| panel.info.name == name)
            .cloned()
    }
    .ok_or_else(|| format!("插件「{name}」未启用"))?;
    if let Some(form) = panel.translate_form(&panel_id, &action_id) {
        return translate_form_action(state.inner(), form, values)
            .await
            .map_err(err);
    }
    panel
        .action(&panel_id, &action_id, values)
        .await
        .map_err(err)
}

/// Host-handled translate form: run the same pipeline as selection translation
/// (primary service + middleware) and answer with the echoed form, the result
/// and meta info — all declarative sections, never plugin HTML.
async fn translate_form_action(
    state: &AppState,
    form: PanelSection,
    values: Option<serde_json::Value>,
) -> anyhow::Result<PanelActionResponse> {
    let PanelSection::Form { id, submit_label, mut fields, behavior } = form else {
        anyhow::bail!("expected a translate form");
    };
    let text_id = fields
        .iter()
        .find(|field| matches!(field.kind, PanelFieldKind::Text | PanelFieldKind::Textarea))
        .map(|field| field.id.clone())
        .ok_or_else(|| anyhow::anyhow!("translate form has no text field"))?;
    let values = values.unwrap_or_else(|| serde_json::json!({}));
    let text = values
        .get(&text_id)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Ok(PanelActionResponse {
            sections: None,
            notice: Some("请输入要翻译的文本".into()),
        });
    }
    let settings = state.settings.read().await.clone();
    let result = state
        .registry
        .read()
        .await
        .translate_one(text.clone(), Some(&settings.service), &settings.target_lang)
        .await;
    let result = apply_middlewares(state, vec![result], &settings.target_lang)
        .await
        .remove(0);
    let service_name = state
        .registry
        .read()
        .await
        .list()
        .into_iter()
        .find(|service| service.id == settings.service)
        .map(|service| service.name)
        .unwrap_or_else(|| settings.service.clone());
    for field in &mut fields {
        if field.id == text_id {
            field.value = Some(PanelScalar::Text(text.clone()));
        }
    }
    let body = match &result.error {
        Some(error) => format!("翻译失败：{error}"),
        None => result.result.clone(),
    };
    Ok(PanelActionResponse {
        sections: Some(vec![
            PanelSection::Form { id, submit_label, fields, behavior },
            PanelSection::Paragraph { text: body },
            PanelSection::KeyValue {
                items: vec![
                    PanelKeyValue { key: "服务".into(), value: service_name },
                    PanelKeyValue { key: "目标语言".into(), value: settings.target_lang.clone() },
                ],
            },
        ]),
        notice: None,
    })
}

#[tauri::command]
pub async fn set_plugin_enabled(
    state: State<'_, AppState>,
    name: String,
    enabled: bool,
) -> Result<Vec<PluginInfo>, String> {
    let plugins_dir = state.data_dir.join("plugins");
    let service_id = format!("plugin:{name}");
    if enabled {
        // Instantiate and check conflicts before persisting `enabled`, so a
        // failed enable leaves both the manifest and the runtime untouched.
        let loaded = PluginHost::load_plugin(&plugins_dir.join(&name), state.plugin_docs.clone())
            .map_err(err)?;
        if let Some(parser) = &loaded.parser {
            let conflicts =
                extension_conflicts_for(state.inner(), &name, &parser.claims).await;
            if !conflicts.is_empty() {
                return Err(format!(
                    "无法启用：{}。请先停用或卸载冲突插件。",
                    conflicts.join("，")
                ));
            }
        }
        PluginHost::set_enabled(&plugins_dir, &name, true).map_err(err)?;
        if let Some(service) = loaded.service {
            state.registry.write().await.register(service);
        }
        if let Some(parser) = loaded.parser {
            let mut parsers = state.parsers.lock().await;
            parsers.retain(|existing| existing.info.name != parser.info.name);
            parsers.push(parser);
        }
        if let Some(panel) = loaded.panel {
            let mut panels = state.plugin_panels.lock().await;
            panels.retain(|existing| existing.info.name != panel.info.name);
            panels.push(panel);
        }
        if let Some(middleware) = loaded.middleware {
            let mut middlewares = state.middlewares.lock().await;
            middlewares.retain(|existing| existing.info.name != middleware.info.name);
            middlewares.push(middleware);
        }
    } else {
        PluginHost::set_enabled(&plugins_dir, &name, false).map_err(err)?;
        state.registry.write().await.unregister(&service_id);
        state.parsers.lock().await.retain(|parser| parser.info.name != name);
        state.plugin_panels.lock().await.retain(|panel| panel.info.name != name);
        state.middlewares.lock().await.retain(|middleware| middleware.info.name != name);
    }
    let snapshot = {
        let mut plugins = state.plugins.lock().await;
        if let Some(info) = plugins.iter_mut().find(|p| p.name == name) {
            info.enabled = enabled;
        }
        plugins.clone()
    };
    if !enabled {
        release_plugin_service(&state, &service_id).await?;
    }
    Ok(snapshot)
}

#[tauri::command]
pub async fn remove_plugin(
    state: State<'_, AppState>,
    name: String,
) -> Result<Vec<PluginInfo>, String> {
    let service_id = format!("plugin:{name}");
    state.registry.write().await.unregister(&service_id);
    let plugins_dir = state.data_dir.join("plugins");
    PluginHost::uninstall(&plugins_dir, &name).map_err(err)?;
    state.parsers.lock().await.retain(|parser| parser.info.name != name);
    state.plugin_panels.lock().await.retain(|panel| panel.info.name != name);
    state.middlewares.lock().await.retain(|middleware| middleware.info.name != name);
    let snapshot = {
        let mut plugins = state.plugins.lock().await;
        plugins.retain(|p| p.name != name);
        plugins.clone()
    };
    release_plugin_service(&state, &service_id).await?;
    Ok(snapshot)
}

/// If the active translation service is the plugin being disabled/removed,
/// fall back to "google" so settings never point at a dangling service.
async fn release_plugin_service(
    state: &State<'_, AppState>,
    service_id: &str,
) -> Result<(), String> {
    let mut settings = state.settings.read().await.clone();
    if settings.service != service_id {
        return Ok(());
    }
    settings.service = "google".into();
    settings
        .save(&state.data_dir.join("settings.json"))
        .map_err(err)?;
    *state.settings.write().await = settings;
    Ok(())
}

#[tauri::command]
pub async fn plugin_readme(state: State<'_, AppState>, name: String) -> Result<String, String> {
    let plugins_dir = state.data_dir.join("plugins");
    PluginHost::read_readme(&plugins_dir, &name).map_err(err)
}

/// Parse a custom document through the enabled parser plugin that claimed its
/// extension. Only the file being opened is read; plugins never see a path.
#[tauri::command]
pub async fn parse_document(
    state: State<'_, AppState>,
    id: String,
) -> Result<ParsedDocument, String> {
    let (path, extension) = {
        let library = state.library.lock().await;
        let doc = library
            .get(&id)
            .ok_or_else(|| format!("document not found: {id}"))?;
        let extension = doc
            .kind
            .extension()
            .ok_or_else(|| "该文档不是插件解析格式".to_string())?
            .to_string();
        (doc.path.clone(), extension)
    };
    let by_extension = {
        let parsers = state.parsers.lock().await;
        parsers
            .iter()
            .find(|parser| parser.claims_extension(&extension))
            .cloned()
    };
    let (parser, extension) = match by_extension {
        Some(parser) => (parser, extension),
        None => magic_parser(state.inner(), Path::new(&path))
            .await
            .ok_or_else(|| {
                format!("未找到可解析 .{extension} 的插件，请安装并启用对应解析插件")
            })?,
    };
    parser.parse(Path::new(&path), &extension).await.map_err(err)
}

/// Publish the active document to plugins that declared `docRead`.
/// `None` clears it when no document is open.
#[tauri::command]
pub async fn set_plugin_document(
    state: State<'_, AppState>,
    document: Option<DocSnapshot>,
) -> Result<(), String> {
    if let Some(doc) = &document {
        if doc.blocks.len() > MAX_DOC_BLOCKS {
            return Err(format!("document has too many blocks (max {MAX_DOC_BLOCKS})"));
        }
        let bytes: usize = doc.blocks.iter().map(|block| block.text.len()).sum();
        if bytes > MAX_DOC_TEXT_BYTES {
            return Err("document text is too large for plugin access".into());
        }
    }
    *state
        .plugin_docs
        .write()
        .map_err(|_| "plugin document context is unavailable".to_string())? = document;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryData {
    pub documents: Vec<DocumentInfo>,
    pub collections: Vec<scholarust_core::Collection>,
}

#[tauri::command]
pub async fn get_library(state: State<'_, AppState>) -> Result<LibraryData, String> {
    let library = state.library.lock().await;
    Ok(LibraryData {
        documents: library.documents.clone(),
        collections: library.collections.clone(),
    })
}

#[tauri::command]
pub async fn create_collection(
    state: State<'_, AppState>,
    name: String,
    parent_id: Option<String>,
) -> Result<scholarust_core::Collection, String> {
    let mut library = state.library.lock().await;
    let collection = library.create_collection(&name, parent_id);
    library.save().map_err(err)?;
    Ok(collection)
}

#[tauri::command]
pub async fn rename_collection(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<(), String> {
    let mut library = state.library.lock().await;
    library.rename_collection(&id, &name).map_err(err)?;
    library.save().map_err(err)
}

#[tauri::command]
pub async fn delete_collection(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let mut library = state.library.lock().await;
    library.delete_collection(&id);
    library.save().map_err(err)
}

#[tauri::command]
pub async fn update_document_meta(
    state: State<'_, AppState>,
    id: String,
    tags: Option<Vec<String>>,
    collection_ids: Option<Vec<String>>,
) -> Result<DocumentInfo, String> {
    let mut library = state.library.lock().await;
    let doc = library
        .update_document_meta(&id, tags, collection_ids)
        .map_err(err)?;
    library.save().map_err(err)?;
    Ok(doc)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub created_at: i64,
    pub text: String,
    #[serde(default)]
    pub quote: Option<String>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_note_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:032x}")
}

fn notes_file(state: &AppState, id: &str) -> Result<std::path::PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("invalid document id: {id}"));
    }
    Ok(state.data_dir.join("notes").join(format!("{id}.json")))
}

fn write_notes(state: &AppState, id: &str, notes: &[Note]) -> Result<(), String> {
    let file = notes_file(state, id)?;
    std::fs::create_dir_all(file.parent().unwrap()).map_err(err)?;
    let raw = serde_json::to_string_pretty(notes).map_err(err)?;
    std::fs::write(file, raw).map_err(err)
}

fn read_notes(state: &AppState, id: &str) -> Result<Vec<Note>, String> {
    let file = notes_file(state, id)?;
    if file.is_file() {
        let raw = std::fs::read_to_string(&file).map_err(err)?;
        return serde_json::from_str(&raw).map_err(err);
    }
    let legacy = state.data_dir.join("notes").join(format!("{id}.md"));
    let content = std::fs::read_to_string(&legacy).unwrap_or_default();
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let created_at = std::fs::metadata(&legacy)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(now_ms);
    let notes = vec![Note {
        id: new_note_id(),
        created_at,
        text: content,
        quote: None,
    }];
    write_notes(state, id, &notes)?;
    let _ = std::fs::remove_file(&legacy);
    Ok(notes)
}

#[tauri::command]
pub async fn list_notes(state: State<'_, AppState>, id: String) -> Result<Vec<Note>, String> {
    read_notes(&state, &id)
}

#[tauri::command]
pub async fn add_note(
    state: State<'_, AppState>,
    id: String,
    text: String,
    quote: Option<String>,
) -> Result<Note, String> {
    let mut notes = read_notes(&state, &id)?;
    let note = Note {
        id: new_note_id(),
        created_at: now_ms(),
        text,
        quote,
    };
    notes.push(note.clone());
    write_notes(&state, &id, &notes)?;
    Ok(note)
}

#[tauri::command]
pub async fn delete_note(
    state: State<'_, AppState>,
    id: String,
    note_id: String,
) -> Result<(), String> {
    let mut notes = read_notes(&state, &id)?;
    notes.retain(|note| note.id != note_id);
    write_notes(&state, &id, &notes)
}

#[tauri::command]
pub async fn model_status(state: State<'_, AppState>) -> Result<crate::model::ModelStatus, String> {
    Ok(state.model.status().await)
}

#[tauri::command]
pub async fn start_model(state: State<'_, AppState>) -> Result<crate::model::ModelStatus, String> {
    state.model.ensure_started().await.map_err(err)?;
    Ok(state.model.status().await)
}

#[tauri::command]
pub async fn stop_model(state: State<'_, AppState>) -> Result<crate::model::ModelStatus, String> {
    state.model.stop().await;
    Ok(state.model.status().await)
}

#[tauri::command]
pub async fn ocr_status(state: State<'_, AppState>) -> Result<crate::model::OcrStatus, String> {
    Ok(state.model.ocr_status().await)
}

#[tauri::command]
pub async fn start_ocr(state: State<'_, AppState>) -> Result<crate::model::OcrStatus, String> {
    state.model.ensure_ocr_started().await.map_err(err)?;
    Ok(state.model.ocr_status().await)
}

#[tauri::command]
pub async fn stop_ocr(state: State<'_, AppState>) -> Result<crate::model::OcrStatus, String> {
    state.model.stop_ocr().await;
    Ok(state.model.ocr_status().await)
}

/// Which OCR model pair was auto-discovered under `models/ocr`.
#[tauri::command]
pub async fn ocr_model_info(state: State<'_, AppState>) -> Result<crate::model::OcrModelInfo, String> {
    Ok(state.model.ocr_model_info())
}

/// Runs OCR on one page image (base64 PNG) and returns the transcribed text.
#[tauri::command]
pub async fn ocr_image(state: State<'_, AppState>, png: String) -> Result<String, String> {
    // A rendered A4 page at 200 DPI stays far below this; reject anything
    // larger so a bad caller cannot exhaust memory through the IPC bridge.
    if png.len() > 48_000_000 {
        return Err("OCR 图片过大".into());
    }
    state.model.ocr_image(&png).await.map_err(err)
}

#[derive(Serialize)]
pub struct LayoutModelInfo {
    pub path: String,
    pub exists: bool,
}

#[tauri::command]
pub async fn layout_model_info(state: State<'_, AppState>) -> Result<LayoutModelInfo, String> {
    let path = state.model.layout_model_path();
    Ok(LayoutModelInfo {
        exists: path.is_file(),
        path: path.to_string_lossy().into_owned(),
    })
}

#[tauri::command]
pub async fn read_layout_model(state: State<'_, AppState>) -> Result<tauri::ipc::Response, String> {
    let path = state.model.layout_model_path();
    let bytes = std::fs::read(&path).map_err(err)?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn detect_layout(
    state: State<'_, AppState>,
    png: Vec<u8>,
) -> Result<Vec<crate::layout::Detection>, String> {
    let path = state.model.layout_model_path();
    tokio::task::spawn_blocking(move || crate::layout::detect_layout(&path, &png))
        .await
        .map_err(err)?
        .map_err(err)
}

pub fn resolve_document_image_path(base: &Path, src: &str) -> Result<std::path::PathBuf, String> {
    let base = base.canonicalize().map_err(err)?;
    let path = base.join(src).canonicalize().map_err(err)?;
    if !path.starts_with(&base) {
        return Err("image path escapes document directory".into());
    }
    Ok(path)
}

#[tauri::command]
pub async fn read_document_image(
    state: State<'_, AppState>,
    id: String,
    src: String,
) -> Result<String, String> {
    let doc_path = {
        let library = state.library.lock().await;
        let doc = library
            .get(&id)
            .ok_or_else(|| format!("document not found: {id}"))?;
        doc.path.clone()
    };
    let base = Path::new(&doc_path)
        .parent()
        .ok_or_else(|| "document has no parent directory".to_string())?;
    let path = resolve_document_image_path(base, &src)?;
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        _ => return Err("unsupported image extension".into()),
    };
    let bytes = std::fs::read(&path).map_err(err)?;
    use base64::Engine;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[tauri::command]
pub fn take_pending_files(state: State<'_, AppState>) -> Vec<String> {
    state
        .pending_open_files
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_popup_payload(state: State<'_, AppState>) -> PopupPayload {
    state.cross_translate.payload_snapshot()
}

#[tauri::command]
pub async fn expand_translate_popup(state: State<'_, AppState>) -> Result<(), String> {
    state.cross_translate.expand_to_card();
    Ok(())
}

#[tauri::command]
pub async fn hide_translate_popup(state: State<'_, AppState>) -> Result<(), String> {
    state.cross_translate.hide_popup();
    Ok(())
}

#[tauri::command]
pub async fn set_popup_pinned(state: State<'_, AppState>, pinned: bool) -> Result<bool, String> {
    Ok(state.cross_translate.set_pinned(pinned))
}

#[tauri::command]
pub async fn set_popup_icon_hovered(
    state: State<'_, AppState>,
    hovered: bool,
) -> Result<(), String> {
    state.cross_translate.set_icon_hovered(hovered);
    Ok(())
}

#[tauri::command]
pub fn popup_start_dragging(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(err)
}

#[tauri::command]
pub async fn open_main_from_popup(
    app: AppHandle,
    state: State<'_, AppState>,
    text: Option<String>,
    panel_id: Option<String>,
) -> Result<(), String> {
    state.cross_translate.hide_popup();
    crate::tray::show_main_window(&app);
    if let Some(panel) = panel_id {
        let _ = app.emit_to("main", "open-panel", panel);
    }
    if let Some(raw) = text {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let _ = app.emit_to("main", "translate-external-text", trimmed.to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_document_image_path;
    use super::*;
    use async_trait::async_trait;
    use scholarust_plugin_host::{empty_doc_context, PluginHost};
    use scholarust_translate::{ServiceRegistry, TranslateService};
    use std::sync::Arc;

    #[test]
    fn resolve_document_image_path_accepts_child() {
        let root = std::env::temp_dir().join("scholarust-img-ok");
        let doc_dir = root.join("doc");
        std::fs::create_dir_all(&doc_dir).unwrap();
        std::fs::write(doc_dir.join("fig.png"), b"x").unwrap();
        let path = resolve_document_image_path(&doc_dir, "fig.png").unwrap();
        assert_eq!(path.file_name().unwrap(), "fig.png");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_document_image_path_rejects_escape() {
        let root = std::env::temp_dir().join("scholarust-img-escape");
        let doc_dir = root.join("doc");
        std::fs::create_dir_all(&doc_dir).unwrap();
        std::fs::write(root.join("secret.png"), b"x").unwrap();
        let err = resolve_document_image_path(&doc_dir, "../secret.png").unwrap_err();
        assert!(err.contains("escapes"));
        let _ = std::fs::remove_dir_all(&root);
    }

    struct MockService;

    #[async_trait]
    impl TranslateService for MockService {
        fn id(&self) -> &str {
            "mock"
        }
        fn name(&self) -> &str {
            "模拟服务"
        }
        async fn translate(
            &self,
            raw: &str,
            _source: &str,
            _target: &str,
        ) -> anyhow::Result<String> {
            Ok(format!("译文：{raw}"))
        }
    }

    #[tokio::test]
    async fn translate_form_action_runs_service_and_middleware() {
        let tmp = std::env::temp_dir().join(format!(
            "scholarust-form-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let plugins_dir = tmp.join("plugins");
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
        let text_info =
            PluginHost::install_zip(&bundled.join("text-translate.zip"), &plugins_dir).unwrap();
        let term_info =
            PluginHost::install_zip(&bundled.join("example-translate.zip"), &plugins_dir).unwrap();
        let text_loaded =
            PluginHost::load_plugin(&plugins_dir.join(&text_info.name), empty_doc_context())
                .unwrap();
        let term_loaded =
            PluginHost::load_plugin(&plugins_dir.join(&term_info.name), empty_doc_context())
                .unwrap();
        let mut registry = ServiceRegistry::new();
        registry.register(Arc::new(MockService));
        let state = AppState {
            library: tokio::sync::Mutex::new(scholarust_core::Library::load(
                tmp.join("library.json"),
            )),
            registry: tokio::sync::RwLock::new(registry),
            settings: tokio::sync::RwLock::new(Settings {
                service: "mock".into(),
                ..Settings::default()
            }),
            openai_config: Arc::new(tokio::sync::RwLock::new(
                Settings::default().to_openai_config(),
            )),
            plugins: tokio::sync::Mutex::new(vec![text_info, term_info]),
            parsers: tokio::sync::Mutex::new(vec![]),
            plugin_panels: tokio::sync::Mutex::new(vec![text_loaded.panel.unwrap()]),
            middlewares: tokio::sync::Mutex::new(vec![term_loaded.middleware.unwrap()]),
            plugin_docs: empty_doc_context(),
            data_dir: tmp.clone(),
            model: Arc::new(crate::model::ModelManager::new(tmp.join("models"))),
            pending_open_files: std::sync::Mutex::new(Vec::new()),
            minimize_to_tray: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            main_in_tray: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            quitting: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tray_cross_app_item: std::sync::Mutex::new(None),
            cross_translate: crate::cross_translate::CrossTranslateController::new(Arc::new(
                std::sync::atomic::AtomicBool::new(false),
            )),
        };
        let panel = state.plugin_panels.lock().await[0].clone();
        let form = panel.translate_form("text-translate", "translate").unwrap();
        let response = translate_form_action(
            &state,
            form,
            Some(serde_json::json!({ "text": "annealing refines grains" })),
        )
        .await
        .unwrap();
        let sections = response.sections.expect("result sections");
        match &sections[0] {
            PanelSection::Form { fields, behavior, .. } => {
                assert!(behavior.is_some());
                match &fields[0].value {
                    Some(PanelScalar::Text(text)) => {
                        assert_eq!(text, "annealing refines grains");
                    }
                    other => panic!("expected echoed text, got {other:?}"),
                }
            }
            other => panic!("expected echoed form, got {other:?}"),
        }
        match &sections[1] {
            PanelSection::Paragraph { text } => {
                assert!(text.contains("译文："), "{text}");
                assert!(text.contains("退火"), "middleware must run: {text}");
            }
            other => panic!("expected result paragraph, got {other:?}"),
        }
        match &sections[2] {
            PanelSection::KeyValue { items } => {
                assert!(items.iter().any(|item| item.key == "服务" && item.value == "模拟服务"));
            }
            other => panic!("expected meta keyValue, got {other:?}"),
        }

        let form = panel.translate_form("text-translate", "translate").unwrap();
        let empty = translate_form_action(&state, form, Some(serde_json::json!({ "text": "  " })))
            .await
            .unwrap();
        assert!(empty.sections.is_none());
        assert!(empty.notice.is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}