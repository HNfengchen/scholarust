use anyhow::Context;
use async_trait::async_trait;
use extism::{Manifest, PluginBuilder, UserData, Wasm, WasmMetadata, PTR};
use scholarust_translate::TranslateService;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;
use zip::ZipArchive;

mod runtime;

pub use runtime::{
    empty_doc_context, DocContext, CALL_FUEL, CALL_TIMEOUT, INIT_FUEL, MAX_DOC_BLOCKS,
    MAX_DOC_TEXT_BYTES, MAX_INPUT_BYTES, MAX_MEMORY_PAGES, MAX_OUTPUT_BYTES, MAX_PARSER_CHUNK_BYTES,
    MAX_WASM_BYTES,
};

/// The host API version this build understands. Manifests without
/// `apiVersion` are treated as version 1, so existing plugins keep loading.
pub const HOST_API_VERSION: u32 = 4;
const MAX_HTTP_HOSTS: usize = 32;
const MAX_PANELS: usize = 8;
const MAX_PANEL_SECTIONS: usize = 32;
const MAX_PANEL_ITEMS: usize = 200;
const MAX_PANEL_TEXT_BYTES: usize = 64 * 1024;

fn default_api_version() -> u32 {
    1
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginKind {
    #[default]
    Translate,
    /// A plugin that only contributes declarative panels.
    Panel,
    /// A plugin that parses custom document formats via an `extract` export.
    Parser,
    /// A plugin applied to every translation result (e.g. glossary cleanup).
    /// It reuses the `translate` export and never appears as a service.
    Middleware,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginPermissions {
    /// Read-only access to the document the user currently has open.
    pub doc_read: bool,
    /// A namespaced, per-plugin persistent key/value store.
    pub storage: bool,
    /// Host whitelist for Extism's HTTP host function. Empty means no network.
    pub http: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelKeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelButtonTone {
    #[default]
    Default,
    Primary,
    Danger,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelActionItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub tone: PanelButtonTone,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelFieldKind {
    Text,
    Textarea,
    Number,
    Select,
    Checkbox,
}

impl Default for PanelFieldKind {
    fn default() -> Self {
        Self::Text
    }
}

/// Host-handled form behaviors: submitting runs the app's translation
/// pipeline instead of the plugin's `action` export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelFormBehavior {
    Translate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelFormOption {
    pub value: String,
    pub label: String,
}

/// Form values are limited to JSON scalars; the host rejects objects/arrays.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PanelScalar {
    Bool(bool),
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelFormField {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: PanelFieldKind,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub value: Option<PanelScalar>,
    #[serde(default)]
    pub options: Vec<PanelFormOption>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelChartKind {
    Bar,
    Line,
    Pie,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelChartSeries {
    pub name: String,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PanelSection {
    Paragraph {
        text: String,
    },
    List {
        items: Vec<String>,
    },
    KeyValue {
        items: Vec<PanelKeyValue>,
    },
    /// Buttons that call the plugin's `action` export.
    Actions {
        items: Vec<PanelActionItem>,
    },
    /// Editable fields; submitting calls `action` with the field values,
    /// unless `behavior` delegates the submit to the host.
    Form {
        id: String,
        #[serde(default)]
        submit_label: String,
        fields: Vec<PanelFormField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        behavior: Option<PanelFormBehavior>,
    },
    /// Invariants: every series has exactly `labels.len()` finite values.
    Chart {
        kind: PanelChartKind,
        #[serde(default)]
        title: String,
        labels: Vec<String>,
        series: Vec<PanelChartSeries>,
    },
}

impl PanelSection {
    fn is_interactive(&self) -> bool {
        matches!(
            self,
            Self::Actions { .. } | Self::Form { behavior: None, .. }
        )
    }

    fn text_len(&self) -> usize {
        match self {
            Self::Paragraph { text } => text.len(),
            Self::List { items } => items.iter().map(String::len).sum(),
            Self::KeyValue { items } => items.iter().map(|item| item.key.len() + item.value.len()).sum(),
            Self::Actions { items } => items
                .iter()
                .map(|item| item.id.len() + item.label.len())
                .sum(),
            Self::Form { id, submit_label, fields, .. } => {
                id.len()
                    + submit_label.len()
                    + fields
                        .iter()
                        .map(|field| {
                            field.id.len()
                                + field.label.len()
                                + field.placeholder.len()
                                + field
                                    .options
                                    .iter()
                                    .map(|option| option.value.len() + option.label.len())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            }
            Self::Chart { title, labels, series, .. } => {
                title.len()
                    + labels.iter().map(String::len).sum::<usize>()
                    + series.iter().map(|series| series.name.len()).sum::<usize>()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelActionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<PanelSection>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

const PANEL_ICONS: [&str; 6] = ["info", "list", "table", "book", "notes", "sparkle"];

/// Host panels that plugin contributions may mount into as tabs.
const HOST_PANELS: [&str; 1] = ["translate"];

fn default_panel_icon() -> String {
    "info".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_panel_icon")]
    pub icon: String,
    /// When true the host asks the plugin's `panel` export for live sections
    /// instead of rendering the static `sections` below.
    #[serde(default)]
    pub dynamic: bool,
    /// Host panel this contribution mounts into as a tab (e.g. "translate")
    /// instead of becoming a standalone right-pane panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach_to: Option<String>,
    #[serde(default)]
    pub sections: Vec<PanelSection>,
}

const BUILTIN_EXTENSIONS: [&str; 7] = ["pdf", "epub", "docx", "md", "markdown", "txt", "text"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParserContribution {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Lowercase extensions this parser claims, e.g. ["foo", "bar"].
    pub extensions: Vec<String>,
    /// Hex byte signatures matched at offset 0, for files without a useful
    /// extension, e.g. ["504b0304"].
    #[serde(default)]
    pub magic: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginContributions {
    pub panels: Vec<PanelContribution>,
    pub parsers: Vec<ParserContribution>,
}

/// Result of a parser plugin. Blocks reuse the reader's block vocabulary so the
/// existing reading view, outline and per-block translation work unchanged.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedDocument {
    pub title: Option<String>,
    pub notice: Option<String>,
    pub blocks: Vec<ParsedBlock>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedBlock {
    pub id: u32,
    pub kind: String,
    pub text: String,
    pub level: u32,
    /// Syntax spans for `line` blocks: coloured bracket pairs, depth-tinted
    /// keys and typed values. Empty means render `text` unstyled.
    pub spans: Vec<ParsedSpan>,
    /// Leading indent in monospace columns for `line` blocks. The reader wraps
    /// long lines at this indent (hanging indent), never at column zero.
    pub indent: u32,
    /// `data:image/...;base64,...` payload for `figure` blocks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// Total file size a parser may stream through `sr_file_read`.
pub const MAX_PARSER_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_PARSER_BLOCKS: usize = 20_000;
const MAX_PARSER_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_PARSER_TITLE_BYTES: usize = 500;
const MAX_PARSER_NOTICE_BYTES: usize = 4096;
const MAX_PARSER_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PARSER_IMAGE_TOTAL: usize = 16 * 1024 * 1024;
const PARSED_BLOCK_KINDS: [&str; 11] = [
    "title",
    "heading",
    "abstract",
    "paragraph",
    "note",
    "reference",
    "references",
    "caption",
    "meta",
    "figure",
    "line",
];
/// Deepest indent a `line` block may claim, in monospace columns.
pub const MAX_PARSED_INDENT: u32 = 64;
/// Deepest nesting depth a syntax span may claim.
pub const MAX_PARSED_SPAN_DEPTH: u32 = 64;
/// Most syntax spans a single block may carry.
pub const MAX_PARSED_SPANS: usize = 1024;
pub const PARSED_SPAN_KINDS: [&str; 10] = [
    "bracket", "key", "string", "number", "boolean", "null", "punct", "comment", "tag", "plain",
];

/// One coloured run of a `line` block. Concatenating all span texts must
/// reproduce the block text exactly.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSpan {
    pub text: String,
    pub kind: String,
    pub depth: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// wasm file name relative to the plugin directory
    pub entry: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    #[serde(default)]
    pub kind: PluginKind,
    #[serde(default)]
    pub permissions: PluginPermissions,
    #[serde(default)]
    pub contributes: PluginContributions,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub enabled: bool,
    pub api_version: u32,
    pub kind: PluginKind,
    pub permissions: PluginPermissions,
    pub contributes: PluginContributions,
    /// Set when the runtime skipped a capability because another enabled
    /// plugin already claims the same extension.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<String>,
}

/// A loaded parser plugin, kept so custom formats can be parsed on demand.
#[derive(Clone)]
pub struct LoadedParser {
    pub info: PluginInfo,
    pub claims: Vec<ParserContribution>,
    plugin: Arc<Mutex<extism::Plugin>>,
    parse: runtime::ParseScope,
}

/// A plugin that serves live content for its dynamic panels.
#[derive(Clone)]
pub struct LoadedPanel {
    pub info: PluginInfo,
    plugin: Arc<Mutex<extism::Plugin>>,
}

impl LoadedPanel {
    pub fn has_panel(&self, panel_id: &str) -> bool {
        self.info
            .contributes
            .panels
            .iter()
            .any(|panel| panel.id == panel_id && panel.dynamic)
    }

    fn declares_panel(&self, panel_id: &str) -> bool {
        self.info
            .contributes
            .panels
            .iter()
            .any(|panel| panel.id == panel_id)
    }

    /// The static host-handled translate form targeted by an action, if any.
    /// The host runs the translation pipeline itself for these forms.
    pub fn translate_form(&self, panel_id: &str, form_id: &str) -> Option<PanelSection> {
        self.info
            .contributes
            .panels
            .iter()
            .find(|panel| panel.id == panel_id)?
            .sections
            .iter()
            .find(|section| {
                matches!(
                    section,
                    PanelSection::Form { id, behavior: Some(PanelFormBehavior::Translate), .. } if id == form_id
                )
            })
            .cloned()
    }

    /// Ask the plugin for a panel's sections. The plugin may use any L2
    /// capability it declared; the host only validates the response shape.
    pub async fn sections(&self, panel_id: &str) -> anyhow::Result<Vec<PanelSection>> {
        anyhow::ensure!(self.has_panel(panel_id), "面板不存在或不是动态面板");
        let request = serde_json::json!({ "panelId": panel_id }).to_string();
        let mut plugin = self.plugin.lock().await;
        let output: Vec<u8> = plugin
            .call("panel", request.as_bytes())
            .context("panel plugin call failed")?;
        anyhow::ensure!(output.len() <= MAX_PANEL_TEXT_BYTES, "动态面板返回的内容过大");
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawPanel {
            #[serde(default)]
            sections: Vec<PanelSection>,
        }
        let raw: RawPanel = serde_json::from_slice(&output).context("动态面板返回了无效 JSON")?;
        validate_sections(&raw.sections)?;
        anyhow::ensure!(
            !raw
                .sections
                .iter()
                .any(|section| matches!(section, PanelSection::Form { behavior: Some(_), .. })),
            "动态面板不支持 translate 行为表单"
        );
        Ok(raw.sections)
    }

    /// Runs a button/form action declared by one of this plugin's panels.
    /// Section mutations come back declaratively, so the host never renders
    /// plugin HTML.
    pub async fn action(
        &self,
        panel_id: &str,
        action_id: &str,
        values: Option<serde_json::Value>,
    ) -> anyhow::Result<PanelActionResponse> {
        anyhow::ensure!(self.declares_panel(panel_id), "面板不存在");
        anyhow::ensure!(
            !action_id.trim().is_empty() && action_id.len() <= 64,
            "无效的动作 id"
        );
        let mut request = serde_json::json!({ "panelId": panel_id, "actionId": action_id });
        if let Some(values) = values {
            validate_action_values(&values)?;
            request["values"] = values;
        }
        let input = request.to_string();
        anyhow::ensure!(input.len() <= MAX_INPUT_BYTES, "动作输入过大");
        let mut plugin = self.plugin.lock().await;
        let output: Vec<u8> = plugin
            .call("action", input.as_bytes())
            .context("panel plugin action call failed")?;
        anyhow::ensure!(output.len() <= MAX_PANEL_TEXT_BYTES, "动作返回的内容过大");
        let response: PanelActionResponse =
            serde_json::from_slice(&output).context("动作返回了无效 JSON")?;
        if let Some(sections) = &response.sections {
            validate_sections(sections)?;
        }
        if let Some(notice) = &response.notice {
            anyhow::ensure!(notice.len() <= 4096, "动作提示过长");
        }
        Ok(response)
    }
}

/// Action values are untrusted form data: scalars only, bounded total size.
fn validate_action_values(values: &serde_json::Value) -> anyhow::Result<()> {
    let object = values
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("动作参数必须是对象"))?;
    anyhow::ensure!(object.len() <= 64, "动作参数过多");
    let mut total = 0usize;
    for (key, value) in object {
        anyhow::ensure!(!key.is_empty() && key.len() <= 64, "动作参数名过长");
        match value {
            serde_json::Value::String(text) => total += text.len(),
            serde_json::Value::Number(_) | serde_json::Value::Bool(_) | serde_json::Value::Null => {}
            _ => anyhow::bail!("动作参数只支持字符串、数字或布尔值"),
        }
    }
    anyhow::ensure!(total <= 64 * 1024, "动作参数字符串总量过大");
    Ok(())
}

/// The extensions a loaded plugin provides. `parser` is `None` for
/// translate/panel plugins; `service` is `None` for non-translators. `panel`
/// is present when the plugin serves at least one dynamic panel.
pub struct LoadedPlugin {
    pub info: PluginInfo,
    pub service: Option<Arc<dyn TranslateService>>,
    pub parser: Option<LoadedParser>,
    pub panel: Option<LoadedPanel>,
    pub middleware: Option<LoadedMiddleware>,
}

/// A plugin applied after the primary translation service, sharing the
/// `translate` export contract: `{"raw": 译文, "targetLang": ...}` → `{"result"}`.
#[derive(Clone)]
pub struct LoadedMiddleware {
    pub info: PluginInfo,
    plugin: Arc<Mutex<extism::Plugin>>,
}

impl LoadedMiddleware {
    pub async fn apply(&self, translated: &str, target_lang: &str) -> anyhow::Result<String> {
        anyhow::ensure!(
            translated.len() <= MAX_INPUT_BYTES,
            "术语中间层输入超过 1 MiB 上限"
        );
        let input =
            serde_json::json!({ "raw": translated, "targetLang": target_lang }).to_string();
        let mut plugin = self.plugin.lock().await;
        let output: Vec<u8> = plugin
            .call("translate", input.as_bytes())
            .context("middleware translate call failed")?;
        anyhow::ensure!(output.len() <= MAX_OUTPUT_BYTES, "middleware output is too large");
        let value: serde_json::Value = serde_json::from_slice(&output)?;
        value
            .get("result")
            .and_then(|v| v.as_str())
            .map(|result| result.to_string())
            .ok_or_else(|| anyhow::anyhow!("middleware returned no 'result' field"))
    }
}

impl LoadedParser {
    pub fn claims_extension(&self, extension: &str) -> bool {
        claims_extension(&self.claims, extension)
    }

    /// Parse a file through the plugin's `extract` export. The plugin receives
    /// the file name, extension and size, then streams the bytes with
    /// `sr_file_read`; it never receives a path or general filesystem access.
    pub async fn parse(&self, path: &Path, extension: &str) -> anyhow::Result<ParsedDocument> {
        let metadata = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("failed to read {}", path.display()))?;
        anyhow::ensure!(
            metadata.len() <= MAX_PARSER_FILE_BYTES as u64,
            "文件超过解析插件上限（{} MiB）",
            MAX_PARSER_FILE_BYTES / (1024 * 1024)
        );
        let request = serde_json::json!({
            "name": path.file_name().and_then(|name| name.to_str()).unwrap_or("document"),
            "extension": extension,
            "size": metadata.len(),
        })
        .to_string();
        let mut plugin = self.plugin.lock().await;
        {
            let mut scope = self
                .parse
                .lock()
                .map_err(|_| anyhow::anyhow!("解析任务状态不可用"))?;
            *scope = Some(runtime::ParseJob {
                path: path.to_path_buf(),
                size: metadata.len(),
            });
        }
        let result = plugin.call("extract", request.as_bytes());
        if let Ok(mut scope) = self.parse.lock() {
            *scope = None;
        }
        let output: Vec<u8> = result.context("parser plugin extract call failed")?;
        parsed_from_output(&output)
    }
}

fn claims_extension(claims: &[ParserContribution], extension: &str) -> bool {
    claims.iter().any(|claim| {
        claim
            .extensions
            .iter()
            .any(|ext| ext.eq_ignore_ascii_case(extension))
    })
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect()
}

/// Whether a parser claims a file by its header bytes (magic signatures).
pub fn claims_magic(claims: &[ParserContribution], head: &[u8]) -> bool {
    claims.iter().any(|claim| {
        claim
            .magic
            .iter()
            .filter_map(|signature| decode_hex(signature.trim()))
            .any(|signature| !signature.is_empty() && head.starts_with(&signature))
    })
}

fn first_conflict(
    claims: &[ParserContribution],
    claimed: &[(String, String)],
) -> Option<(String, String)> {
    for claim in claims {
        for extension in &claim.extensions {
            let lower = extension.to_ascii_lowercase();
            if let Some((_, other)) = claimed.iter().find(|(existing, _)| *existing == lower) {
                return Some((lower, other.clone()));
            }
        }
    }
    None
}

fn extension_conflicts(plugins_dir: &Path, manifest: &PluginManifest) -> Vec<ExtensionConflict> {
    let mut conflicts = Vec::new();
    if manifest.contributes.parsers.is_empty() {
        return conflicts;
    }
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return conflicts;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(other) = read_manifest(&dir) else {
            continue;
        };
        if other.name == manifest.name || !other.enabled {
            continue;
        }
        for claim in &manifest.contributes.parsers {
            for extension in &claim.extensions {
                if claims_extension(&other.contributes.parsers, extension) {
                    conflicts.push(ExtensionConflict {
                        extension: extension.to_ascii_lowercase(),
                        plugin: other.name.clone(),
                    });
                }
            }
        }
    }
    conflicts
}

fn wasm_digest(wasm: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(wasm)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn compare_versions(previous: &str, next: &str) -> VersionChange {
    let previous = previous.trim().trim_start_matches('v');
    let next = next.trim().trim_start_matches('v');
    match (semver::Version::parse(previous), semver::Version::parse(next)) {
        (Ok(previous), Ok(next)) if next > previous => VersionChange::Upgrade,
        (Ok(previous), Ok(next)) if next < previous => VersionChange::Downgrade,
        (Ok(_), Ok(_)) => VersionChange::Same,
        _ if previous == next => VersionChange::Same,
        _ => VersionChange::Different,
    }
}

/// Validate the JSON a parser plugin returned. Kept separate from the plugin
/// call so the output contract is testable without a Wasm toolchain.
fn parsed_from_output(output: &[u8]) -> anyhow::Result<ParsedDocument> {
    anyhow::ensure!(output.len() <= MAX_OUTPUT_BYTES, "解析插件输出过大");
    let raw: RawParsed = serde_json::from_slice(output).context("解析插件返回了无效 JSON")?;
    if let Some(title) = &raw.title {
        anyhow::ensure!(title.len() <= MAX_PARSER_TITLE_BYTES, "解析插件标题过长");
    }
    if let Some(notice) = &raw.notice {
        anyhow::ensure!(notice.len() <= MAX_PARSER_NOTICE_BYTES, "解析插件提示过长");
    }
    anyhow::ensure!(raw.blocks.len() <= MAX_PARSER_BLOCKS, "解析插件返回的块过多");
    let mut total = 0usize;
    let mut image_total = 0usize;
    let mut blocks = Vec::with_capacity(raw.blocks.len());
    for (index, block) in raw.blocks.into_iter().enumerate() {
        let kind = if block.kind.trim().is_empty() {
            "paragraph".to_string()
        } else {
            block.kind
        };
        anyhow::ensure!(
            PARSED_BLOCK_KINDS.contains(&kind.as_str()),
            "解析插件返回了未知块类型: {kind}"
        );
        if let Some(image) = &block.image {
            anyhow::ensure!(kind == "figure", "只有 figure 块可以携带图片");
            anyhow::ensure!(
                image.len() <= MAX_PARSER_IMAGE_BYTES,
                "解析插件返回的图片过大"
            );
            anyhow::ensure!(
                image.starts_with("data:image/") && image.contains(";base64,"),
                "图片必须是 data:image/...;base64 数据"
            );
            let payload = image.split_once(";base64,").map(|(_, rest)| rest).unwrap_or("");
            anyhow::ensure!(
                payload.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')),
                "图片数据不是有效的 base64"
            );
            image_total += image.len();
            anyhow::ensure!(image_total <= MAX_PARSER_IMAGE_TOTAL, "解析插件返回的图片总大小过大");
        } else {
            anyhow::ensure!(kind != "figure", "figure 块必须携带图片");
        }
        total += block.text.len();
        anyhow::ensure!(total <= MAX_PARSER_TEXT_BYTES, "解析插件返回的文本过多");
        anyhow::ensure!(
            block.indent <= MAX_PARSED_INDENT,
            "解析插件返回的缩进过深: {}",
            block.indent
        );
        anyhow::ensure!(
            block.spans.len() <= MAX_PARSED_SPANS,
            "解析插件返回的着色分段过多"
        );
        let mut joined = String::new();
        for span in &block.spans {
            anyhow::ensure!(
                PARSED_SPAN_KINDS.contains(&span.kind.as_str()),
                "解析插件返回了未知着色类型: {}",
                span.kind
            );
            anyhow::ensure!(
                span.depth <= MAX_PARSED_SPAN_DEPTH,
                "解析插件返回的着色层级过深: {}",
                span.depth
            );
            joined.push_str(&span.text);
        }
        anyhow::ensure!(
            block.spans.is_empty() || joined == block.text,
            "着色分段拼接后与块文本不一致"
        );
        blocks.push(ParsedBlock {
            id: index as u32,
            kind,
            text: block.text,
            level: block.level.min(6),
            spans: block
                .spans
                .into_iter()
                .map(|span| ParsedSpan { text: span.text, kind: span.kind, depth: span.depth })
                .collect(),
            indent: block.indent,
            image: block.image,
        });
    }
    Ok(ParsedDocument {
        title: raw.title,
        notice: raw.notice,
        blocks,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawParsed {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    notice: Option<String>,
    #[serde(default)]
    blocks: Vec<RawBlock>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBlock {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    level: u32,
    #[serde(default)]
    spans: Vec<RawSpan>,
    #[serde(default)]
    indent: u32,
    #[serde(default)]
    image: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSpan {
    #[serde(default)]
    text: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    depth: u32,
}

impl PluginInfo {
    fn from_manifest(manifest: &PluginManifest) -> Self {
        Self {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            enabled: manifest.enabled,
            api_version: manifest.api_version,
            kind: manifest.kind,
            permissions: manifest.permissions.clone(),
            contributes: manifest.contributes.clone(),
            conflict: None,
        }
    }
}

/// The document shape shared with plugins that declare `docRead`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocSnapshot {
    pub title: String,
    #[serde(default)]
    pub blocks: Vec<DocBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocBlock {
    pub id: u32,
    pub kind: String,
    pub text: String,
}

/// Plugin names double as directory names under `plugins/`, so they must be
/// safe single path components. Unicode names (e.g. Chinese) are allowed.
pub fn validate_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        anyhow::bail!("plugin name must not be empty");
    }
    if name.contains('/') || name.contains('\\') {
        anyhow::bail!("plugin name must not contain path separators: {name}");
    }
    if name.contains("..") {
        anyhow::bail!("plugin name must not contain '..': {name}");
    }
    if name.chars().any(|c| c.is_control()) {
        anyhow::bail!("plugin name must not contain control characters");
    }
    if name.starts_with('.') {
        anyhow::bail!("plugin name must not start with '.': {name}");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VersionChange {
    New,
    Upgrade,
    Downgrade,
    Same,
    Different,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionConflict {
    pub extension: String,
    pub plugin: String,
}

/// Everything the UI needs to ask for informed consent before installing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPreview {
    pub info: PluginInfo,
    /// SHA-256 of the package's wasm entry.
    pub digest: String,
    pub installed: Option<PluginInfo>,
    pub version_change: VersionChange,
    /// Extensions already claimed by *other* enabled plugins.
    pub conflicts: Vec<ExtensionConflict>,
}

struct PluginPackage {
    manifest: PluginManifest,
    wasm: Vec<u8>,
    readme: Option<String>,
}

/// Loads WASM plugins (Extism runtime). A `translate` plugin exports
/// `translate`: JSON in {"raw","targetLang"} -> JSON out {"result"} and is
/// registered as an extra translation service. A `panel` plugin only carries
/// declarative UI contributions. Both kinds share the same L1 limits and L2
/// host capabilities.
pub struct PluginHost {
    pub plugins: Vec<PluginInfo>,
    pub services: Vec<Arc<dyn TranslateService>>,
    pub parsers: Vec<LoadedParser>,
    pub panels: Vec<LoadedPanel>,
    pub middlewares: Vec<LoadedMiddleware>,
    docs: DocContext,
}

impl PluginHost {
    pub fn load_dir(dir: &Path) -> Self {
        Self::load_dir_with_context(dir, empty_doc_context())
    }

    pub fn load_dir_with_context(dir: &Path, docs: DocContext) -> Self {
        let mut host = Self {
            plugins: Vec::new(),
            services: Vec::new(),
            parsers: Vec::new(),
            panels: Vec::new(),
            middlewares: Vec::new(),
            docs,
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return host;
        };
        let mut claimed: Vec<(String, String)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            match Self::load_one(&path, &host.docs) {
                Ok(mut loaded) => {
                    if let Some(service) = loaded.service {
                        host.services.push(service);
                    }
                    if let Some(parser) = loaded.parser {
                        if let Some((extension, other)) = first_conflict(&parser.claims, &claimed) {
                            let message = format!(".{extension} 已被插件「{other}」使用");
                            eprintln!("plugin {}: {message}", loaded.info.name);
                            loaded.info.conflict = Some(message);
                        } else {
                            for claim in &parser.claims {
                                for extension in &claim.extensions {
                                    claimed.push((extension.to_ascii_lowercase(), loaded.info.name.clone()));
                                }
                            }
                            host.parsers.push(parser);
                        }
                    }
                    if let Some(panel) = loaded.panel {
                        host.panels.push(panel);
                    }
                    if let Some(middleware) = loaded.middleware {
                        host.middlewares.push(middleware);
                    }
                    host.plugins.push(loaded.info);
                }
                Err(err) => {
                    eprintln!("failed to load plugin {}: {err}", path.display());
                }
            }
        }
        host
    }

    /// Loads a plugin directory. Disabled plugins yield info only; enabled
    /// plugins yield info plus a live service when they are translators.
    fn load_one(dir: &Path, docs: &DocContext) -> anyhow::Result<LoadedPlugin> {
        let manifest = read_manifest(dir)?;
        validate_manifest(&manifest)?;
        let info = PluginInfo::from_manifest(&manifest);
        if manifest.enabled {
            instantiate_plugin(dir, &manifest, info, docs.clone())
        } else {
            Ok(LoadedPlugin {
                info,
                service: None,
                parser: None,
                panel: None,
                middleware: None,
            })
        }
    }

    /// Loads the manifest (whatever its `enabled` value) and instantiates the
    /// extension. Used right after import / enable.
    pub fn load_plugin(dir: &Path, docs: DocContext) -> anyhow::Result<LoadedPlugin> {
        let manifest = read_manifest(dir)?;
        validate_manifest(&manifest)?;
        let info = PluginInfo::from_manifest(&manifest);
        instantiate_plugin(dir, &manifest, info, docs)
    }

    /// Reads and validates a plugin package without touching the plugins
    /// directory. `plugin.json` may sit at the archive root or under a single
    /// top-level folder.
    fn read_package(zip_path: &Path) -> anyhow::Result<PluginPackage> {
        let file = std::fs::File::open(zip_path)
            .with_context(|| format!("failed to open plugin zip: {}", zip_path.display()))?;
        let mut archive = ZipArchive::new(file).context("invalid zip archive")?;

        // Index file entries by normalized name (zip uses '/', be lenient
        // about '\\' produced by some Windows archivers).
        let mut entries: HashMap<String, usize> = HashMap::new();
        for i in 0..archive.len() {
            let entry = archive.by_index(i).context("failed to read zip entry")?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().replace('\\', "/").trim_end_matches('/').to_string();
            entries.insert(name, i);
        }

        // Exactly one plugin.json: at root or under a single top-level folder.
        let mut prefixes: Vec<String> = Vec::new();
        if entries.contains_key("plugin.json") {
            prefixes.push(String::new());
        }
        for name in entries.keys() {
            if let Some(folder) = name.strip_suffix("/plugin.json") {
                if !folder.is_empty() && !folder.contains('/') {
                    prefixes.push(format!("{folder}/"));
                }
            }
        }
        let prefix = match prefixes.len() {
            0 => anyhow::bail!("zip does not contain a plugin.json"),
            1 => prefixes.remove(0),
            _ => anyhow::bail!("zip contains multiple plugin.json candidates"),
        };

        let manifest_index = entries[&format!("{prefix}plugin.json")];
        let mut manifest_text = String::new();
        archive
            .by_index(manifest_index)
            .context("failed to read plugin.json from zip")?
            .read_to_string(&mut manifest_text)
            .context("failed to read plugin.json from zip")?;
        let manifest: PluginManifest =
            serde_json::from_str(&manifest_text).context("invalid plugin.json")?;
        validate_manifest(&manifest)?;

        let wasm_name = format!("{prefix}{}", manifest.entry);
        let wasm_index = *entries
            .get(&wasm_name)
            .with_context(|| format!("zip is missing wasm entry: {wasm_name}"))?;
        let mut wasm = Vec::new();
        archive
            .by_index(wasm_index)
            .context("failed to read wasm from zip")?
            .read_to_end(&mut wasm)
            .context("failed to read wasm from zip")?;

        let readme = match entries.get(&format!("{prefix}README.md")) {
            Some(&readme_index) => {
                let mut readme = String::new();
                archive
                    .by_index(readme_index)
                    .context("failed to read README.md from zip")?
                    .read_to_string(&mut readme)
                    .context("failed to read README.md from zip")?;
                Some(readme)
            }
            None => None,
        };

        Ok(PluginPackage { manifest, wasm, readme })
    }

    /// Describes what installing this package would do: identity, digest,
    /// version change and any extension already claimed by another plugin.
    /// The UI shows this before asking for consent.
    pub fn inspect_zip(zip_path: &Path, plugins_dir: &Path) -> anyhow::Result<PluginPreview> {
        let package = Self::read_package(zip_path)?;
        let installed = read_manifest(&plugins_dir.join(&package.manifest.name))
            .ok()
            .map(|manifest| PluginInfo::from_manifest(&manifest));
        Ok(PluginPreview {
            info: PluginInfo::from_manifest(&package.manifest),
            digest: wasm_digest(&package.wasm),
            version_change: match &installed {
                None => VersionChange::New,
                Some(previous) => compare_versions(&previous.version, &package.manifest.version),
            },
            installed,
            conflicts: extension_conflicts(plugins_dir, &package.manifest),
        })
    }

    /// Installs a plugin from a ZIP package. The wasm is instantiated and its
    /// exports are checked before anything is written to disk. Installing over
    /// an existing plugin of the same name upgrades it in place; a package
    /// whose extensions collide with another enabled plugin is rejected.
    pub fn install_zip(zip_path: &Path, plugins_dir: &Path) -> anyhow::Result<PluginInfo> {
        let PluginPackage { manifest, wasm, readme } = Self::read_package(zip_path)?;
        let conflicts = extension_conflicts(plugins_dir, &manifest);
        if !conflicts.is_empty() {
            let detail = conflicts
                .iter()
                .map(|conflict| format!(".{} 已被「{}」使用", conflict.extension, conflict.plugin))
                .collect::<Vec<_>>()
                .join("，");
            anyhow::bail!("扩展名冲突：{detail}。请先停用或卸载对应插件。");
        }

        // Validate before touching the plugins directory; the probe runs under
        // the same fuel/memory/timeout limits as a real instance.
        let target = plugins_dir.join(&manifest.name);
        {
            let probe = build_plugin(&manifest.name, &target, &manifest, wasm.clone(), empty_doc_context())
                .context("failed to instantiate wasm")?
                .0;
            validate_exports(&probe, &manifest)?;
        }

        if target.exists() {
            std::fs::remove_dir_all(&target)
                .with_context(|| format!("failed to replace existing plugin: {}", manifest.name))?;
        }
        std::fs::create_dir_all(&target).context("failed to create plugin directory")?;
        // `entry` was validated as a plain file name, so serialize as-is.
        std::fs::write(
            target.join("plugin.json"),
            serde_json::to_string_pretty(&manifest).context("failed to serialize plugin.json")?,
        )
        .context("failed to write plugin.json")?;
        std::fs::write(target.join(&manifest.entry), &wasm)
            .with_context(|| format!("failed to write wasm entry: {}", manifest.entry))?;

        if let Some(readme) = readme {
            std::fs::write(target.join("README.md"), readme)
                .context("failed to write plugin README.md")?;
        }

        Ok(PluginInfo::from_manifest(&manifest))
    }

    /// Reads a plugin's bundled README.md; returns an empty string when the
    /// plugin ships none. The name is validated before touching the filesystem.
    pub fn read_readme(plugins_dir: &Path, name: &str) -> anyhow::Result<String> {
        validate_name(name)?;
        let path = plugins_dir.join(name).join("README.md");
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e).with_context(|| format!("failed to read README for plugin: {name}")),
        }
    }

    /// Persists the enabled flag in the plugin's plugin.json.
    pub fn set_enabled(plugins_dir: &Path, name: &str, enabled: bool) -> anyhow::Result<()> {
        validate_name(name)?;
        let file = plugins_dir.join(name).join("plugin.json");
        let mut manifest = read_manifest(&plugins_dir.join(name))?;
        manifest.enabled = enabled;
        std::fs::write(
            &file,
            serde_json::to_string_pretty(&manifest).context("failed to serialize plugin.json")?,
        )
        .with_context(|| format!("failed to write plugin.json for plugin: {name}"))?;
        Ok(())
    }

    /// Removes the plugin directory entirely.
    pub fn uninstall(plugins_dir: &Path, name: &str) -> anyhow::Result<()> {
        validate_name(name)?;
        let dir = plugins_dir.join(name);
        std::fs::remove_dir_all(&dir)
            .with_context(|| format!("failed to remove plugin: {name}"))?;
        Ok(())
    }
}

fn read_manifest(dir: &Path) -> anyhow::Result<PluginManifest> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json"))?)
        .context("invalid plugin.json")
}

fn validate_manifest(manifest: &PluginManifest) -> anyhow::Result<()> {
    validate_name(&manifest.name)?;
    if manifest.version.trim().is_empty() {
        anyhow::bail!("plugin version must not be empty");
    }
    if manifest.api_version == 0 || manifest.api_version > HOST_API_VERSION {
        anyhow::bail!(
            "plugin apiVersion {} is not supported by this host (1..={HOST_API_VERSION})",
            manifest.api_version
        );
    }
    if manifest.entry.is_empty()
        || manifest.entry.contains("..")
        || manifest.entry.contains('/')
        || manifest.entry.contains('\\')
        || manifest.entry.contains(':')
    {
        anyhow::bail!("invalid wasm entry (must be a plain file name): {}", manifest.entry);
    }
    match manifest.kind {
        PluginKind::Translate | PluginKind::Panel | PluginKind::Parser | PluginKind::Middleware => {}
        PluginKind::Other => anyhow::bail!("该插件类型尚未开放"),
    }
    if manifest.permissions.http.len() > MAX_HTTP_HOSTS {
        anyhow::bail!("too many HTTP hosts (max {MAX_HTTP_HOSTS})");
    }
    for host in &manifest.permissions.http {
        validate_http_host(host)?;
    }
    if manifest.contributions_size() > MAX_PANEL_TEXT_BYTES {
        anyhow::bail!("declarative panel content is too large");
    }
    if manifest.contributes.panels.len() > MAX_PANELS {
        anyhow::bail!("too many contributed panels (max {MAX_PANELS})");
    }
    if manifest.kind == PluginKind::Panel && manifest.contributes.panels.is_empty() {
        anyhow::bail!("a panel plugin must contribute at least one panel");
    }
    if manifest.kind != PluginKind::Parser && !manifest.contributes.parsers.is_empty() {
        anyhow::bail!("only parser plugins may declare contributes.parsers");
    }
    if manifest.kind == PluginKind::Parser && manifest.contributes.parsers.is_empty() {
        anyhow::bail!("a parser plugin must claim at least one extension");
    }
    let mut seen_extensions = std::collections::HashSet::new();
    for parser in &manifest.contributes.parsers {
        let id = parser.id.trim();
        if id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            anyhow::bail!("invalid parser id (use letters, digits, '-' or '_')");
        }
        if parser.label.len() > 80 {
            anyhow::bail!("parser label is too long");
        }
        if parser.extensions.is_empty() || parser.extensions.len() > 16 {
            anyhow::bail!("a parser must claim between 1 and 16 extensions");
        }
        for extension in &parser.extensions {
            let ext = extension.trim();
            if ext.is_empty()
                || ext.len() > 16
                || !ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                anyhow::bail!("invalid extension: {extension:?}");
            }
            let lower = ext.to_ascii_lowercase();
            if BUILTIN_EXTENSIONS.contains(&lower.as_str()) {
                anyhow::bail!("extension .{ext} is handled by a built-in reader");
            }
            if !seen_extensions.insert(lower) {
                anyhow::bail!("duplicate parser extension: .{ext}");
            }
        }
        if parser.magic.len() > 8 {
            anyhow::bail!("a parser may declare at most 8 magic signatures");
        }
        for magic in &parser.magic {
            let bytes = magic.trim();
            if bytes.len() < 2
                || bytes.len() > 64
                || bytes.len() % 2 != 0
                || !bytes.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                anyhow::bail!("invalid magic signature (expected an even-length hex string): {magic:?}");
            }
        }
    }
    for panel in &manifest.contributes.panels {
        let id = panel.id.trim();
        if id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            anyhow::bail!("invalid panel id (use letters, digits, '-' or '_')");
        }
        if panel.title.trim().is_empty() || panel.title.len() > 120 {
            anyhow::bail!("invalid panel title");
        }
        if !PANEL_ICONS.contains(&panel.icon.as_str()) {
            anyhow::bail!("invalid panel icon: {}", panel.icon);
        }
        if panel.description.len() > 500 || panel.sections.len() > MAX_PANEL_SECTIONS {
            anyhow::bail!("panel content is too large");
        }
        if let Some(host) = &panel.attach_to {
            if manifest.api_version < 4 {
                anyhow::bail!("attachTo requires apiVersion 4");
            }
            if !HOST_PANELS.contains(&host.as_str()) {
                anyhow::bail!("unknown attachTo host panel: {host}");
            }
        }
        if panel
            .sections
            .iter()
            .any(|section| matches!(section, PanelSection::Form { behavior: Some(_), .. }))
        {
            if manifest.api_version < 4 {
                anyhow::bail!("form behavior requires apiVersion 4");
            }
            if panel.dynamic {
                anyhow::bail!("translate behavior forms are only supported in static panels");
            }
        }
        validate_sections(&panel.sections)?;
    }
    let interactive = manifest
        .contributes
        .panels
        .iter()
        .any(|panel| panel.sections.iter().any(PanelSection::is_interactive));
    if interactive && manifest.api_version < 3 {
        anyhow::bail!("interactive panel sections require apiVersion 3");
    }
    Ok(())
}

fn validate_sections(sections: &[PanelSection]) -> anyhow::Result<()> {
    if sections.len() > MAX_PANEL_SECTIONS {
        anyhow::bail!("panel content is too large");
    }
    for section in sections {
        let budget = if matches!(section, PanelSection::Form { .. }) {
            32 * 1024
        } else {
            16 * 1024
        };
        if section.text_len() > budget {
            anyhow::bail!("panel content is too large");
        }
        match section {
            PanelSection::Paragraph { .. } => {}
            PanelSection::List { items } => {
                if items.len() > MAX_PANEL_ITEMS
                    || items.iter().any(|item| item.len() > 4 * 1024)
                {
                    anyhow::bail!("panel content is too large");
                }
            }
            PanelSection::KeyValue { items } => {
                if items.len() > MAX_PANEL_ITEMS
                    || items
                        .iter()
                        .any(|item| item.key.len() > 4 * 1024 || item.value.len() > 4 * 1024)
                {
                    anyhow::bail!("panel content is too large");
                }
            }
            PanelSection::Actions { items } => validate_actions(items)?,
            PanelSection::Form { id, submit_label, fields, behavior } => {
                validate_form(id, submit_label, fields)?;
                if behavior.is_some()
                    && !fields
                        .iter()
                        .any(|field| matches!(field.kind, PanelFieldKind::Text | PanelFieldKind::Textarea))
                {
                    anyhow::bail!("a translate form needs a text or textarea field");
                }
            }
            PanelSection::Chart { labels, series, .. } => validate_chart(labels, series)?,
        }
    }
    Ok(())
}

fn valid_control_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn validate_actions(items: &[PanelActionItem]) -> anyhow::Result<()> {
    if items.is_empty() || items.len() > 8 {
        anyhow::bail!("actions must contain between 1 and 8 buttons");
    }
    let mut seen = std::collections::HashSet::new();
    for item in items {
        if !valid_control_id(&item.id) {
            anyhow::bail!("invalid action id (use letters, digits, '-' or '_')");
        }
        if !seen.insert(item.id.as_str()) {
            anyhow::bail!("duplicate action id: {}", item.id);
        }
        let label = item.label.trim();
        if label.is_empty() || label.len() > 64 {
            anyhow::bail!("invalid action label");
        }
    }
    Ok(())
}

fn validate_form(id: &str, submit_label: &str, fields: &[PanelFormField]) -> anyhow::Result<()> {
    if !valid_control_id(id) || submit_label.len() > 64 {
        anyhow::bail!("invalid form id or submit label");
    }
    if fields.is_empty() || fields.len() > 12 {
        anyhow::bail!("a form must declare between 1 and 12 fields");
    }
    let mut seen = std::collections::HashSet::new();
    for field in fields {
        if !valid_control_id(&field.id) || !seen.insert(field.id.as_str()) {
            anyhow::bail!("invalid or duplicate form field id: {}", field.id);
        }
        let label = field.label.trim();
        if label.is_empty() || label.len() > 80 || field.placeholder.len() > 200 {
            anyhow::bail!("invalid form field label or placeholder");
        }
        if field.kind == PanelFieldKind::Select {
            if field.options.is_empty() || field.options.len() > 32 {
                anyhow::bail!("a select field must declare between 1 and 32 options");
            }
            let mut values = std::collections::HashSet::new();
            for option in &field.options {
                if option.value.is_empty()
                    || option.value.len() > 200
                    || option.label.len() > 80
                    || !values.insert(option.value.as_str())
                {
                    anyhow::bail!("invalid or duplicate select option");
                }
            }
        } else if !field.options.is_empty() {
            anyhow::bail!("only select fields may declare options");
        }
        if let (Some(min), Some(max)) = (field.min, field.max) {
            if !min.is_finite() || !max.is_finite() || min > max {
                anyhow::bail!("invalid number range");
            }
        }
    }
    Ok(())
}

fn validate_chart(labels: &[String], series: &[PanelChartSeries]) -> anyhow::Result<()> {
    if labels.is_empty() || labels.len() > 64 || labels.iter().any(|label| label.len() > 120) {
        anyhow::bail!("a chart must have between 1 and 64 labels");
    }
    if series.is_empty() || series.len() > 4 {
        anyhow::bail!("a chart must have between 1 and 4 series");
    }
    for entry in series {
        if entry.name.len() > 80 {
            anyhow::bail!("chart series name is too long");
        }
        if entry.values.len() != labels.len() || entry.values.iter().any(|value| !value.is_finite()) {
            anyhow::bail!("chart series must provide one finite value per label");
        }
    }
    Ok(())
}

fn validate_http_host(host: &str) -> anyhow::Result<()> {
    let host = host.trim();
    if host.is_empty() || host.len() > 253 || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        anyhow::bail!("invalid HTTP host: {host:?}");
    }
    if host == "*" || host == "**" || host.chars().all(|c| c == '*' || c == '.') {
        anyhow::bail!("wildcard-only HTTP host is not allowed");
    }
    let lower = host.to_ascii_lowercase();
    let blocked = lower == "localhost"
        || lower == "127.0.0.1"
        || lower == "0.0.0.0"
        || lower == "::1"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.contains("127.")
        || lower.starts_with("10.")
        || lower.starts_with("192.168.")
        || (lower.starts_with("172.")
            && lower
                .split('.')
                .nth(1)
                .and_then(|octet| octet.parse::<u8>().ok())
                .is_some_and(|octet| (16..=31).contains(&octet)));
    if blocked {
        anyhow::bail!("HTTP host must not point at the local machine or a private network: {host}");
    }
    Ok(())
}

fn validate_exports(plugin: &extism::Plugin, manifest: &PluginManifest) -> anyhow::Result<()> {
    match manifest.kind {
        PluginKind::Translate | PluginKind::Middleware
            if !plugin.function_exists("translate") =>
        {
            anyhow::bail!("plugin does not export a 'translate' function")
        }
        PluginKind::Parser if !plugin.function_exists("extract") => {
            anyhow::bail!("parser plugin does not export an 'extract' function")
        }
        _ => {}
    }
    if manifest.contributes.panels.iter().any(|panel| panel.dynamic)
        && !plugin.function_exists("panel")
    {
        anyhow::bail!("dynamic panels require a 'panel' export");
    }
    let interactive = manifest
        .contributes
        .panels
        .iter()
        .any(|panel| panel.sections.iter().any(PanelSection::is_interactive));
    if interactive && !plugin.function_exists("action") {
        anyhow::bail!("interactive panels require an 'action' export");
    }
    Ok(())
}

impl PluginManifest {
    fn contributions_size(&self) -> usize {
        self.contributes
            .panels
            .iter()
            .map(|panel| {
                panel.description.len()
                    + panel
                        .sections
                        .iter()
                        .map(PanelSection::text_len)
                        .sum::<usize>()
            })
            .sum::<usize>()
            + self
                .contributes
                .parsers
                .iter()
                .map(|parser| parser.label.len() + parser.extensions.iter().map(String::len).sum::<usize>())
                .sum::<usize>()
    }
}

fn build_plugin(
    name: &str,
    dir: &Path,
    manifest: &PluginManifest,
    wasm: Vec<u8>,
    docs: DocContext,
) -> anyhow::Result<(extism::Plugin, runtime::ParseScope)> {
    anyhow::ensure!(
        wasm.len() <= MAX_WASM_BYTES,
        "wasm entry is too large (max {MAX_WASM_BYTES} bytes)"
    );
    let memory = extism_manifest::MemoryOptions::new()
        .with_max_pages(MAX_MEMORY_PAGES)
        .with_max_http_response_bytes(MAX_OUTPUT_BYTES as u64)
        .with_max_var_bytes(256 * 1024);
    let mut source = Manifest::new([Wasm::Data {
        data: wasm,
        meta: WasmMetadata::default(),
    }])
    .with_memory_options(memory)
    .with_timeout(CALL_TIMEOUT);
    source = if manifest.permissions.http.is_empty() {
        source.disallow_all_hosts()
    } else {
        source.with_allowed_hosts(manifest.permissions.http.clone().into_iter())
    };
    let runtime = Arc::new(runtime::PluginRuntime {
        name: name.to_string(),
        dir: dir.to_path_buf(),
        permissions: manifest.permissions.clone(),
        docs,
        parse: runtime::empty_parse_scope(),
    });
    let parse = runtime.parse.clone();
    let plugin = PluginBuilder::new(source)
        .with_wasi(true)
        .with_fuel_limit(CALL_FUEL)
        .with_initialization_fuel_limit(INIT_FUEL)
        .with_function("sr_storage_get", [PTR], [PTR], UserData::new(runtime.clone()), runtime::host_storage_get)
        .with_function("sr_storage_set", [PTR], [PTR], UserData::new(runtime.clone()), runtime::host_storage_set)
        .with_function("sr_storage_delete", [PTR], [PTR], UserData::new(runtime.clone()), runtime::host_storage_delete)
        .with_function("sr_doc_read", [PTR], [PTR], UserData::new(runtime.clone()), runtime::host_doc_read)
        .with_function("sr_file_read", [PTR], [PTR], UserData::new(runtime.clone()), runtime::host_file_read)
        .with_function("sr_log", [PTR], [PTR], UserData::new(runtime), runtime::host_log)
        .build()
        .context("failed to instantiate wasm")?;
    Ok((plugin, parse))
}

fn instantiate_plugin(
    dir: &Path,
    manifest: &PluginManifest,
    info: PluginInfo,
    docs: DocContext,
) -> anyhow::Result<LoadedPlugin> {
    let wasm = std::fs::read(dir.join(&manifest.entry))
        .with_context(|| format!("missing wasm entry: {}", manifest.entry))?;
    let (plugin, parse) = build_plugin(&manifest.name, dir, manifest, wasm, docs)?;
    validate_exports(&plugin, manifest)?;
    let plugin = Arc::new(Mutex::new(plugin));
    // Interactive actions (buttons/forms) also need the live plugin handle,
    // even for panels whose sections are mostly static.
    let panel = (!manifest.contributes.panels.is_empty()).then(|| LoadedPanel {
        info: info.clone(),
        plugin: plugin.clone(),
    });
    match manifest.kind {
        PluginKind::Translate => Ok(LoadedPlugin {
            info,
            service: Some(Arc::new(PluginTranslateService {
                id: format!("plugin:{}", manifest.name),
                name: manifest.name.clone(),
                plugin,
            })),
            parser: None,
            panel,
            middleware: None,
        }),
        PluginKind::Parser => Ok(LoadedPlugin {
            info: info.clone(),
            service: None,
            parser: Some(LoadedParser {
                info,
                claims: manifest.contributes.parsers.clone(),
                plugin,
                parse,
            }),
            panel,
            middleware: None,
        }),
        PluginKind::Middleware => Ok(LoadedPlugin {
            info: info.clone(),
            service: None,
            parser: None,
            panel,
            middleware: Some(LoadedMiddleware {
                info,
                plugin,
            }),
        }),
        _ => Ok(LoadedPlugin {
            info,
            service: None,
            parser: None,
            panel,
            middleware: None,
        }),
    }
}

struct PluginTranslateService {
    id: String,
    name: String,
    plugin: Arc<Mutex<extism::Plugin>>,
}

#[async_trait]
impl TranslateService for PluginTranslateService {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn translate(
        &self,
        raw: &str,
        _source_lang: &str,
        target_lang: &str,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(raw.len() <= MAX_INPUT_BYTES, "翻译输入超过 1 MiB 上限");
        let input = serde_json::json!({ "raw": raw, "targetLang": target_lang }).to_string();
        let mut plugin = self.plugin.lock().await;
        let output: Vec<u8> = plugin
            .call("translate", input.as_bytes())
            .context("plugin translate call failed")?;
        anyhow::ensure!(output.len() <= MAX_OUTPUT_BYTES, "plugin output is too large");
        let value: serde_json::Value = serde_json::from_slice(&output)?;
        let result = value
            .get("result")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("plugin returned no 'result' field"))?;
        Ok(result.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    /// Temp dir that cleans itself up even when a test panics.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let unique = format!(
                "scholarust-plugin-host-test-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn manifest_enabled_defaults_to_true() {
        let manifest: PluginManifest = serde_json::from_str(
            r#"{"name":"示例","version":"0.1.0","entry":"x.wasm"}"#,
        )
        .unwrap();
        assert!(manifest.enabled);

        let manifest: PluginManifest = serde_json::from_str(
            r#"{"name":"示例","version":"0.1.0","entry":"x.wasm","enabled":false}"#,
        )
        .unwrap();
        assert!(!manifest.enabled);
    }

    #[test]
    fn validate_name_rules() {
        for bad in ["../evil", "a/b", "a\\b", "", ".hidden", "a..b", "a\0b"] {
            assert!(validate_name(bad).is_err(), "should reject: {bad:?}");
        }
        assert!(validate_name("材料专业英文术语").is_ok());
        assert!(validate_name("my-plugin_2").is_ok());
    }

    #[test]
    fn install_zip_without_manifest_fails() {
        let tmp = TempDir::new("no-manifest");
        let zip_path = tmp.path().join("pkg.zip");
        write_zip(&zip_path, &[("readme.txt", b"not a plugin")]);
        let result = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins"));
        assert!(result.is_err());
    }

    #[test]
    fn install_zip_rejects_traversal_name() {
        let tmp = TempDir::new("bad-name");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = br#"{"name":"../evil","version":"0.1.0","entry":"x.wasm"}"#;
        write_zip(&zip_path, &[("plugin.json", manifest)]);
        let result = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins"));
        assert!(result.is_err());
    }

    #[test]
    fn install_zip_rejects_traversal_entry() {
        let tmp = TempDir::new("bad-entry");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = br#"{"name":"ok","version":"0.1.0","entry":"../../evil.wasm"}"#;
        write_zip(&zip_path, &[("plugin.json", manifest)]);
        let result = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins"));
        assert!(result.is_err());
    }

    #[test]
    fn install_zip_rejects_multiple_manifests() {
        let tmp = TempDir::new("multi-manifest");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = br#"{"name":"ok","version":"0.1.0","entry":"x.wasm"}"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest), ("nested/plugin.json", manifest)],
        );
        let result = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins"));
        assert!(result.is_err());
    }

    #[test]
    fn set_enabled_and_uninstall_round_trip() {
        let tmp = TempDir::new("enable-uninstall");
        let plugins_dir = tmp.path().join("plugins");
        let plugin_dir = plugins_dir.join("测试插件");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"测试插件","version":"0.1.0","entry":"x.wasm"}"#,
        )
        .unwrap();

        PluginHost::set_enabled(&plugins_dir, "测试插件", false).unwrap();
        let manifest = read_manifest(&plugin_dir).unwrap();
        assert!(!manifest.enabled);

        PluginHost::set_enabled(&plugins_dir, "测试插件", true).unwrap();
        let manifest = read_manifest(&plugin_dir).unwrap();
        assert!(manifest.enabled);

        assert!(PluginHost::set_enabled(&plugins_dir, "../evil", true).is_err());
        assert!(PluginHost::uninstall(&plugins_dir, "../evil").is_err());

        PluginHost::uninstall(&plugins_dir, "测试插件").unwrap();
        assert!(!plugin_dir.exists());
    }

    /// Smallest valid wasm that exports a no-op `translate`, enough to pass
    /// the install-time instantiation probe without a real toolchain build.
    const MINIMAL_WASM: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
        0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type: () -> ()
        0x03, 0x02, 0x01, 0x00, // func 0 : type 0
        0x07, 0x0d, 0x01, 0x09, b't', b'r', b'a', b'n', b's', b'l', b'a', b't', b'e', 0x00,
        0x00, // export "translate" = func 0
        0x0a, 0x04, 0x01, 0x02, 0x00, 0x0b, // code: empty body
    ];

    #[test]
    fn install_zip_extracts_readme() {
        let tmp = TempDir::new("readme");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"带说明插件","version":"0.1.0","entry":"x.wasm"}"#.as_bytes();
        let readme = "# 插件说明\n这是 README。";
        write_zip(
            &zip_path,
            &[
                ("plugin.json", manifest),
                ("x.wasm", MINIMAL_WASM),
                ("README.md", readme.as_bytes()),
            ],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        assert_eq!(info.name, "带说明插件");
        assert_eq!(
            PluginHost::read_readme(&plugins_dir, "带说明插件").unwrap(),
            readme
        );
    }

    #[test]
    fn install_zip_without_readme_returns_empty() {
        let tmp = TempDir::new("no-readme");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"无说明插件","version":"0.1.0","entry":"x.wasm"}"#.as_bytes();
        write_zip(
            &zip_path,
            &[("plugin.json", manifest), ("x.wasm", MINIMAL_WASM)],
        );
        let plugins_dir = tmp.path().join("plugins");
        PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        assert_eq!(
            PluginHost::read_readme(&plugins_dir, "无说明插件").unwrap(),
            ""
        );
    }

    #[test]
    fn middleware_plugins_stay_out_of_the_service_list() {
        let tmp = TempDir::new("middleware-list");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest =
            r#"{"name":"术语中间层","version":"0.1.0","entry":"x.wasm","kind":"middleware"}"#;
        write_zip(
            &zip_path,
            &[
                ("plugin.json", manifest.as_bytes()),
                ("x.wasm", MINIMAL_WASM),
            ],
        );
        let plugins_dir = tmp.path().join("plugins");
        PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        let host = PluginHost::load_dir(&plugins_dir);
        assert!(
            host.services.is_empty(),
            "middleware must not register as a translation service"
        );
        assert_eq!(host.middlewares.len(), 1);
        assert_eq!(host.middlewares[0].info.kind, PluginKind::Middleware);
    }

    #[tokio::test]
    async fn middleware_rewrites_a_translation_result() {
        let json = r#"{"result":"校正后译文"}"#;
        let stores: String = json
            .bytes()
            .enumerate()
            .map(|(i, byte)| {
                format!("(call $store_u8 (i64.add (local.get $p) (i64.const {i})) (i32.const {byte}))")
            })
            .collect();
        let source = format!(
            r#"(module
                (import "extism:host/env" "alloc" (func $alloc (param i64) (result i64)))
                (import "extism:host/env" "store_u8" (func $store_u8 (param i64 i32)))
                (import "extism:host/env" "output_set" (func $output_set (param i64 i64)))
                (func (export "translate")
                    (local $p i64)
                    (local.set $p (call $alloc (i64.const {len})))
                    {stores}
                    (call $output_set (local.get $p) (i64.const {len}))
                )
            )"#,
            len = json.len()
        );
        let wasm = wat::parse_str(source).unwrap();
        let tmp = TempDir::new("middleware-apply");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"术语中间层","version":"0.1.0","entry":"x.wasm","kind":"middleware","apiVersion":2}"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", &wasm)],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        assert_eq!(info.kind, PluginKind::Middleware);
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        assert!(loaded.service.is_none());
        let middleware = loaded.middleware.expect("middleware loaded");
        assert_eq!(
            middleware.apply("原始译文", "zh-CN").await.unwrap(),
            "校正后译文"
        );
    }

    #[test]
    fn interactive_panel_sections_validate() {
        let section: PanelSection = serde_json::from_value(serde_json::json!({
            "type": "actions",
            "items": [{ "id": "refresh", "label": "刷新", "tone": "primary" }]
        }))
        .unwrap();
        validate_sections(&[section]).unwrap();

        let form: PanelSection = serde_json::from_value(serde_json::json!({
            "type": "form", "id": "settings", "submitLabel": "保存",
            "fields": [
                { "id": "name", "label": "名称" },
                { "id": "count", "label": "数量", "kind": "number", "min": 0, "max": 10 },
                { "id": "mode", "label": "模式", "kind": "select", "options": [{ "value": "a", "label": "A" }] },
                { "id": "enabled", "label": "启用", "kind": "checkbox" }
            ]
        }))
        .unwrap();
        validate_sections(&[form]).unwrap();

        let chart: PanelSection = serde_json::from_value(serde_json::json!({
            "type": "chart", "kind": "bar", "labels": ["A", "B"],
            "series": [{ "name": "数量", "values": [1, 2] }]
        }))
        .unwrap();
        validate_sections(&[chart]).unwrap();
    }

    #[test]
    fn form_submit_label_round_trips_camel_case() {
        let form: PanelSection = serde_json::from_value(serde_json::json!({
            "type": "form", "id": "f", "submitLabel": "保存",
            "fields": [{ "id": "name", "label": "名称" }]
        }))
        .unwrap();
        match &form {
            PanelSection::Form { submit_label, .. } => assert_eq!(submit_label, "保存"),
            other => panic!("expected form, got {other:?}"),
        }
        let json = serde_json::to_value(&form).unwrap();
        assert_eq!(json["submitLabel"], "保存");
    }

    #[test]
    fn interactive_sections_reject_bad_shapes() {
        let bad = |value: serde_json::Value| -> PanelSection {
            serde_json::from_value(value).unwrap()
        };
        let duplicate_actions = bad(serde_json::json!({
            "type": "actions",
            "items": [{ "id": "a", "label": "A" }, { "id": "a", "label": "B" }]
        }));
        assert!(validate_sections(&[duplicate_actions]).is_err());

        let select_without_options = bad(serde_json::json!({
            "type": "form", "id": "f",
            "fields": [{ "id": "x", "label": "X", "kind": "select" }]
        }));
        assert!(validate_sections(&[select_without_options]).is_err());

        let chart_mismatch = bad(serde_json::json!({
            "type": "chart", "kind": "line", "labels": ["A", "B"],
            "series": [{ "name": "s", "values": [1] }]
        }));
        assert!(validate_sections(&[chart_mismatch]).is_err());
    }

    #[test]
    fn interactive_sections_require_api_version_3() {
        let manifest: PluginManifest = serde_json::from_value(serde_json::json!({
            "name": "交互面板", "version": "0.1.0", "entry": "x.wasm", "kind": "panel",
            "apiVersion": 2,
            "contributes": { "panels": [{
                "id": "main", "title": "面板",
                "sections": [{ "type": "actions", "items": [{ "id": "go", "label": "执行" }] }]
            }] }
        }))
        .unwrap();
        let error = validate_manifest(&manifest).unwrap_err();
        assert!(error.to_string().contains("apiVersion 3"));
    }

    #[test]
    fn action_values_reject_nested_and_oversized_data() {
        assert!(validate_action_values(&serde_json::json!({ "name": "ok", "n": 1, "flag": true })).is_ok());
        assert!(validate_action_values(&serde_json::json!({ "nested": { "a": 1 } })).is_err());
        assert!(validate_action_values(&serde_json::json!({ "list": [1, 2] })).is_err());
        let huge = "x".repeat(64 * 1024 + 1);
        assert!(validate_action_values(&serde_json::json!({ "text": huge })).is_err());
    }

    #[test]
    fn interactive_panels_need_the_action_export() {
        let tmp = TempDir::new("action-export");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"缺导出","version":"0.1.0","entry":"x.wasm","kind":"panel","apiVersion":3,"contributes":{"panels":[{"id":"main","title":"面板","sections":[{"type":"actions","items":[{"id":"go","label":"执行"}]}]}]}}"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", MINIMAL_WASM)],
        );
        let error = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins")).unwrap_err();
        assert!(error.to_string().contains("action"));
    }

    #[tokio::test]
    async fn panel_actions_return_declarative_sections() {
        let json = r#"{"notice":"已保存","sections":[{"type":"paragraph","text":"完成"}]}"#;
        let stores: String = json
            .bytes()
            .enumerate()
            .map(|(i, byte)| {
                format!("(call $store_u8 (i64.add (local.get $p) (i64.const {i})) (i32.const {byte}))")
            })
            .collect();
        let source = format!(
            r#"(module
                (import "extism:host/env" "alloc" (func $alloc (param i64) (result i64)))
                (import "extism:host/env" "store_u8" (func $store_u8 (param i64 i32)))
                (import "extism:host/env" "output_set" (func $output_set (param i64 i64)))
                (func (export "panel")
                    (local $p i64)
                    (local.set $p (call $alloc (i64.const {len})))
                    {stores}
                    (call $output_set (local.get $p) (i64.const {len}))
                )
                (func (export "action")
                    (local $p i64)
                    (local.set $p (call $alloc (i64.const {len})))
                    {stores}
                    (call $output_set (local.get $p) (i64.const {len}))
                )
            )"#,
            len = json.len()
        );
        let wasm = wat::parse_str(source).unwrap();
        let tmp = TempDir::new("panel-action-e2e");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"交互面板","version":"0.1.0","entry":"x.wasm","kind":"panel","apiVersion":3,"contributes":{"panels":[{"id":"main","title":"面板","dynamic":true}]}}"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", &wasm)],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        let panel = loaded.panel.expect("panel loaded");
        let response = panel
            .action("main", "save", Some(serde_json::json!({ "name": "x" })))
            .await
            .unwrap();
        assert_eq!(response.notice.as_deref(), Some("已保存"));
        assert_eq!(response.sections.unwrap().len(), 1);
    }

    const EMPTY_WASM: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
    ];
    const EXTRACT_WASM: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
        0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type: () -> ()
        0x03, 0x02, 0x01, 0x00, // func 0 : type 0
        0x07, 0x0b, 0x01, 0x07, b'e', b'x', b't', b'r', b'a', b'c', b't', 0x00, 0x00,
        0x0a, 0x04, 0x01, 0x02, 0x00, 0x0b, // code: empty body
    ];

    #[test]
    fn legacy_manifest_keeps_working_with_defaults() {
        let manifest: PluginManifest = serde_json::from_str(
            r#"{"name":"旧插件","version":"0.1.0","entry":"x.wasm"}"#,
        )
        .unwrap();
        validate_manifest(&manifest).unwrap();
        assert_eq!(manifest.api_version, 1);
        assert_eq!(manifest.kind, PluginKind::Translate);
        assert!(manifest.permissions.http.is_empty());
        assert!(manifest.contributes.panels.is_empty());
    }

    #[test]
    fn manifest_v2_parses_permissions_and_declarative_panels() {
        let manifest: PluginManifest = serde_json::from_str(
            r#"{
                "name":"术语面板","version":"1.0.0","entry":"x.wasm","apiVersion":2,"kind":"panel",
                "permissions":{"docRead":true,"storage":true,"http":["api.example.com"]},
                "contributes":{"panels":[{
                    "id":"about","title":"关于",
                    "sections":[
                        {"type":"paragraph","text":"说明"},
                        {"type":"list","items":["A","B"]},
                        {"type":"keyValue","items":[{"key":"版本","value":"1.0"}]}
                    ]
                }]}
            }"#,
        )
        .unwrap();
        validate_manifest(&manifest).unwrap();
        assert_eq!(manifest.kind, PluginKind::Panel);
        assert!(manifest.permissions.doc_read);
        assert_eq!(manifest.permissions.http, vec!["api.example.com"]);
        assert_eq!(manifest.contributes.panels[0].sections.len(), 3);
    }

    #[test]
    fn info_serializes_the_v2_contract_for_the_frontend() {
        let manifest: PluginManifest = serde_json::from_str(
            r#"{
                "name":"面板","version":"1.0.0","entry":"x.wasm","apiVersion":2,"kind":"panel",
                "permissions":{"docRead":true,"storage":false,"http":["api.example.com"]},
                "contributes":{"panels":[{"id":"about","title":"关于","sections":[{"type":"paragraph","text":"hi"}]}]}
            }"#,
        )
        .unwrap();
        let json = serde_json::to_value(PluginInfo::from_manifest(&manifest)).unwrap();
        assert_eq!(json["apiVersion"], 2);
        assert_eq!(json["kind"], "panel");
        assert_eq!(json["permissions"]["docRead"], true);
        assert_eq!(json["permissions"]["http"][0], "api.example.com");
        assert_eq!(json["contributes"]["panels"][0]["sections"][0]["type"], "paragraph");

        let doc = DocSnapshot {
            title: "Paper".into(),
            blocks: vec![DocBlock { id: 1, kind: "paragraph".into(), text: "text".into() }],
        };
        let json = serde_json::to_value(doc).unwrap();
        assert_eq!(json["blocks"][0]["kind"], "paragraph");
    }

    #[test]
    fn manifest_validation_rejects_unsupported_versions_kinds_and_hosts() {
        let base = |extra: &str| -> PluginManifest {
            serde_json::from_str(&format!(
                r#"{{"name":"校验","version":"0.1.0","entry":"x.wasm"{extra}}}"#
            ))
            .unwrap()
        };
        assert!(validate_manifest(&base(r#","apiVersion":5"#)).is_err());
        assert!(validate_manifest(&base(r#","apiVersion":4"#)).is_ok());
        assert!(validate_manifest(&base(r#","apiVersion":0"#)).is_err());
        assert!(validate_manifest(&base(r#","kind":"theme""#)).is_err());
        for host in ["*", "localhost", "127.0.0.1", "10.0.0.8", "192.168.1.2", "172.16.3.4"] {
            let manifest = base(&format!(
                r#","permissions":{{"http":["{host}"]}}"#
            ));
            assert!(validate_manifest(&manifest).is_err(), "should reject {host}");
        }
        let manifest = base(r#","kind":"panel""#);
        assert!(validate_manifest(&manifest).is_err(), "panel needs content");
    }

    #[test]
    fn panel_plugin_installs_without_a_translate_export() {
        let tmp = TempDir::new("panel-install");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{
            "name":"面板插件","version":"0.1.0","entry":"x.wasm","apiVersion":2,"kind":"panel",
            "contributes":{"panels":[{"id":"about","title":"关于","sections":[{"type":"paragraph","text":"hi"}]}]}
        }"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", EMPTY_WASM)],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        assert_eq!(info.kind, PluginKind::Panel);
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join("面板插件"), empty_doc_context()).unwrap();
        assert_eq!(loaded.info.contributes.panels.len(), 1);
        assert!(loaded.service.is_none());
        assert!(loaded.parser.is_none());
    }

    #[test]
    fn translate_plugin_still_requires_the_translate_export() {
        let tmp = TempDir::new("translate-export");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = r#"{"name":"无导出","version":"0.1.0","entry":"x.wasm"}"#;
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", EMPTY_WASM)],
        );
        let error = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins")).unwrap_err();
        assert!(error.to_string().contains("translate"));
    }

    #[test]
    fn bundled_example_plugin_installs_as_middleware() {
        let zip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/example-translate.zip");
        assert!(zip.is_file(), "bundled example plugin is missing: {}", zip.display());
        let tmp = TempDir::new("bundled-example");
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip, &plugins_dir).unwrap();
        assert_eq!(info.kind, PluginKind::Middleware);
        let host = PluginHost::load_dir(&plugins_dir);
        assert!(
            host.services.is_empty(),
            "the terminology middleware must not be listed as a translation service"
        );
        assert_eq!(host.middlewares.len(), 1);
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        assert!(loaded.middleware.is_some());
        assert!(loaded.service.is_none());
        assert!(loaded.parser.is_none());
    }

    #[tokio::test]
    async fn bundled_example_plugin_rewrites_translated_text() {
        let zip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/example-translate.zip");
        let tmp = TempDir::new("bundled-middleware");
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip, &plugins_dir).unwrap();
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        let middleware = loaded.middleware.unwrap();
        let result = middleware
            .apply("The annealing process refines the grain structure.", "zh-CN")
            .await
            .unwrap();
        assert!(result.contains("退火"), "unexpected rewrite: {result}");
    }

    fn parser_manifest(extensions: &[&str]) -> String {
        let list = extensions
            .iter()
            .map(|ext| format!("\"{ext}\""))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"name":"自定义解析","version":"0.1.0","entry":"x.wasm","apiVersion":2,"kind":"parser",
                "contributes":{{"parsers":[{{"id":"custom","label":"自定义格式","extensions":[{list}]}}]}}}}"#
        )
    }

    #[test]
    fn parser_manifest_rejects_builtin_and_duplicate_extensions() {
        for extensions in [vec!["pdf"], vec!["foo", "FOO"], vec!["a.b"]] {
            let manifest: PluginManifest =
                serde_json::from_str(&parser_manifest(&extensions)).unwrap();
            assert!(
                validate_manifest(&manifest).is_err(),
                "should reject {extensions:?}"
            );
        }
        let manifest: PluginManifest = serde_json::from_str(&parser_manifest(&["foo", "bar"])).unwrap();
        validate_manifest(&manifest).unwrap();
    }

    #[test]
    fn parser_plugin_installs_with_extract_export_and_keeps_claims() {
        let tmp = TempDir::new("parser-install");
        let zip_path = tmp.path().join("pkg.zip");
        write_zip(
            &zip_path,
            &[
                ("plugin.json", parser_manifest(&["foo"]).as_bytes()),
                ("x.wasm", EXTRACT_WASM),
            ],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        assert_eq!(info.kind, PluginKind::Parser);
        assert_eq!(info.contributes.parsers[0].extensions, vec!["foo"]);
        let loaded = PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        let parser = loaded.parser.expect("parser must be loaded");
        assert!(loaded.service.is_none());
        assert!(parser.claims_extension("foo"));
        assert!(parser.claims_extension("FOO"));
        assert!(!parser.claims_extension("bar"));
    }

    #[test]
    fn parser_plugin_without_extract_is_rejected() {
        let tmp = TempDir::new("parser-no-extract");
        let zip_path = tmp.path().join("pkg.zip");
        write_zip(
            &zip_path,
            &[
                ("plugin.json", parser_manifest(&["foo"]).as_bytes()),
                ("x.wasm", EMPTY_WASM),
            ],
        );
        let error = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins")).unwrap_err();
        assert!(error.to_string().contains("extract"));
    }

    #[tokio::test]
    async fn parser_parses_a_file_end_to_end() {
        let json = r#"{"title":"Foo","blocks":[{"kind":"heading","text":"Intro","level":1},{"kind":"paragraph","text":"Body"}]}"#;
        let stores: String = json
            .bytes()
            .enumerate()
            .map(|(i, byte)| {
                format!("(call $store_u8 (i64.add (local.get $p) (i64.const {i})) (i32.const {byte}))")
            })
            .collect();
        let source = format!(
            r#"(module
                (import "extism:host/env" "alloc" (func $alloc (param i64) (result i64)))
                (import "extism:host/env" "store_u8" (func $store_u8 (param i64 i32)))
                (import "extism:host/env" "output_set" (func $output_set (param i64 i64)))
                (func (export "extract")
                    (local $p i64)
                    (local.set $p (call $alloc (i64.const {len})))
                    {stores}
                    (call $output_set (local.get $p) (i64.const {len}))
                )
            )"#,
            len = json.len()
        );
        let wasm = wat::parse_str(source).unwrap();
        let tmp = TempDir::new("parser-e2e");
        let zip_path = tmp.path().join("pkg.zip");
        write_zip(
            &zip_path,
            &[
                ("plugin.json", parser_manifest(&["foo"]).as_bytes()),
                ("x.wasm", &wasm),
            ],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        let loaded = PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        let parser = loaded.parser.unwrap();
        let file = tmp.path().join("sample.foo");
        std::fs::write(&file, b"raw bytes").unwrap();
        let parsed = parser.parse(&file, "foo").await.unwrap();
        assert_eq!(parsed.title.as_deref(), Some("Foo"));
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.blocks[0].kind, "heading");
        assert_eq!(parsed.blocks[1].text, "Body");
    }

    #[test]
    fn parser_output_contract_validates_kinds_text_and_defaults() {
        let output = br#"{
            "title":"Paper","notice":"n",
            "blocks":[
                {"kind":"heading","text":"Intro","level":1},
                {"text":"plain"},
                {"kind":"figure","text":"bad"}
            ]
        }"#;
        assert!(parsed_from_output(output).is_err(), "figure is not representable");

        let output = br#"{"blocks":[{"kind":"heading","text":"Intro","level":9},{"text":"plain"}]}"#;
        let parsed = parsed_from_output(output).unwrap();
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.blocks[0].kind, "heading");
        assert_eq!(parsed.blocks[0].level, 6);
        assert_eq!(parsed.blocks[1].kind, "paragraph");
        assert_eq!(parsed.blocks[1].id, 1);
        assert!(parsed_from_output(br#"{"blocks":[]}"#).is_ok());
        assert!(parsed_from_output(b"not json").is_err());
    }

    #[test]
    fn read_readme_missing_plugin_and_traversal() {
        let tmp = TempDir::new("readme-guard");
        assert_eq!(
            PluginHost::read_readme(tmp.path(), "不存在的插件").unwrap(),
            ""
        );
        assert!(PluginHost::read_readme(tmp.path(), "../evil").is_err());
    }

    fn json_returning_wasm(export: &str, json: &str) -> Vec<u8> {
        let stores: String = json
            .bytes()
            .enumerate()
            .map(|(i, byte)| {
                format!("(call $store_u8 (i64.add (local.get $p) (i64.const {i})) (i32.const {byte}))")
            })
            .collect();
        wat::parse_str(format!(
            r#"(module
                (import "extism:host/env" "alloc" (func $alloc (param i64) (result i64)))
                (import "extism:host/env" "store_u8" (func $store_u8 (param i64 i32)))
                (import "extism:host/env" "output_set" (func $output_set (param i64 i64)))
                (func (export "{export}")
                    (local $p i64)
                    (local.set $p (call $alloc (i64.const {len})))
                    {stores}
                    (call $output_set (local.get $p) (i64.const {len}))
                )
            )"#,
            len = json.len()
        ))
        .unwrap()
    }

    fn parser_manifest_named(name: &str, version: &str, extensions: &[&str]) -> String {
        let list = extensions
            .iter()
            .map(|ext| format!("\"{ext}\""))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"name":"{name}","version":"{version}","entry":"x.wasm","apiVersion":2,"kind":"parser",
                "contributes":{{"parsers":[{{"id":"custom","extensions":[{list}]}}]}}}}"#
        )
    }

    #[test]
    fn parser_magic_signatures_are_validated_and_matched() {
        let manifest: PluginManifest = serde_json::from_str(
            r#"{"name":"魔数解析","version":"1.0.0","entry":"x.wasm","apiVersion":2,"kind":"parser",
                "contributes":{"parsers":[{"id":"magic","extensions":["foo"],"magic":["0a0b","ff"]}]}}"#,
        )
        .unwrap();
        validate_manifest(&manifest).unwrap();
        assert!(claims_magic(&manifest.contributes.parsers, &[0x0a, 0x0b, 0x01]));
        assert!(!claims_magic(&manifest.contributes.parsers, &[0x0a, 0x0c]));

        for bad in ["0", "xyz", "0a0"] {
            let manifest: PluginManifest = serde_json::from_str(&format!(
                r#"{{"name":"魔数解析","version":"1.0.0","entry":"x.wasm","kind":"parser",
                    "contributes":{{"parsers":[{{"id":"magic","extensions":["foo"],"magic":["{bad}"]}}]}}}}"#
            ))
            .unwrap();
            assert!(validate_manifest(&manifest).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn parser_output_accepts_figures_and_rejects_non_data_urls() {
        let image = "data:image/png;base64,iVBORw0KGgo=";
        let parsed = parsed_from_output(
            format!(r#"{{"blocks":[{{"kind":"figure","text":"图 1","image":"{image}"}}]}}"#).as_bytes(),
        )
        .unwrap();
        assert_eq!(parsed.blocks[0].kind, "figure");
        assert_eq!(parsed.blocks[0].image.as_deref(), Some(image));

        assert!(parsed_from_output(br#"{"blocks":[{"kind":"figure","text":"x"}]}"#).is_err());
        assert!(parsed_from_output(
            br#"{"blocks":[{"kind":"figure","text":"x","image":"https://example.com/a.png"}]}"#
        )
        .is_err());
        assert!(parsed_from_output(
            br#"{"blocks":[{"kind":"paragraph","text":"x","image":"data:image/png;base64,AA=="}]}"#
        )
        .is_err());
        assert!(parsed_from_output(
            br#"{"blocks":[{"kind":"figure","text":"x","image":"data:image/png;base64,@@@"}]}"#
        )
        .is_err());
    }

    #[test]
    fn parser_output_line_blocks_carry_indent_and_old_payloads_default_to_zero() {
        let parsed = parsed_from_output(
            br#"{"blocks":[{"kind":"line","text":"\"key\": {","indent":2},{"kind":"line","text":"\"a\": 1","indent":4}]}"#,
        )
        .unwrap();
        assert_eq!(parsed.blocks[0].kind, "line");
        assert_eq!(parsed.blocks[0].indent, 2);
        assert_eq!(parsed.blocks[1].indent, 4);

        let legacy = parsed_from_output(br#"{"blocks":[{"kind":"paragraph","text":"x"}]}"#).unwrap();
        assert_eq!(legacy.blocks[0].indent, 0);

        let deep = parsed_from_output(
            format!(r#"{{"blocks":[{{"kind":"line","text":"x","indent":{}}}]}}"#, MAX_PARSED_INDENT)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(deep.blocks[0].indent, MAX_PARSED_INDENT);
        assert!(parsed_from_output(
            format!(r#"{{"blocks":[{{"kind":"line","text":"x","indent":{}}}]}}"#, MAX_PARSED_INDENT + 1)
                .as_bytes()
        )
        .is_err());
        assert!(parsed_from_output(br#"{"blocks":[{"kind":"struct","text":"x"}]}"#).is_err());
    }

    #[test]
    fn parser_output_spans_default_empty_and_validate_kind_depth_and_join() {
        let parsed = parsed_from_output(
            br#"{"blocks":[{"kind":"line","text":"\"a\": [","spans":[{"text":"\"a\"","kind":"key","depth":1},{"text":": ","kind":"punct","depth":1},{"text":"[","kind":"bracket","depth":1}]},{"kind":"line","text":"plain"}]}"#,
        )
        .unwrap();
        assert_eq!(parsed.blocks[0].spans.len(), 3);
        assert_eq!(parsed.blocks[0].spans[0].kind, "key");
        assert_eq!(parsed.blocks[0].spans[2].depth, 1);
        assert!(parsed.blocks[1].spans.is_empty());

        let legacy = parsed_from_output(br#"{"blocks":[{"kind":"paragraph","text":"x"}]}"#).unwrap();
        assert!(legacy.blocks[0].spans.is_empty());

        assert!(parsed_from_output(
            br#"{"blocks":[{"kind":"line","text":"ab","spans":[{"text":"a","kind":"key","depth":0}]}]}"#
        )
        .is_err());
        assert!(parsed_from_output(
            br#"{"blocks":[{"kind":"line","text":"a","spans":[{"text":"a","kind":"rainbow","depth":0}]}]}"#
        )
        .is_err());
        assert!(parsed_from_output(
            format!(
                r#"{{"blocks":[{{"kind":"line","text":"a","spans":[{{"text":"a","kind":"key","depth":{}}}]}}]}}"#,
                MAX_PARSED_SPAN_DEPTH + 1
            )
            .as_bytes()
        )
        .is_err());
    }

    #[test]
    fn preview_reports_versions_digest_and_extension_conflicts() {
        let tmp = TempDir::new("preview");
        let plugins_dir = tmp.path().join("plugins");
        let first = tmp.path().join("first.zip");
        write_zip(
            &first,
            &[
                ("plugin.json", parser_manifest_named("解析甲", "1.0.0", &["foo"]).as_bytes()),
                ("x.wasm", EXTRACT_WASM),
            ],
        );
        PluginHost::install_zip(&first, &plugins_dir).unwrap();

        let conflicting = tmp.path().join("conflicting.zip");
        write_zip(
            &conflicting,
            &[
                ("plugin.json", parser_manifest_named("解析乙", "1.0.0", &["foo"]).as_bytes()),
                ("x.wasm", EXTRACT_WASM),
            ],
        );
        let preview = PluginHost::inspect_zip(&conflicting, &plugins_dir).unwrap();
        assert_eq!(preview.version_change, VersionChange::New);
        assert!(preview.installed.is_none());
        assert_eq!(preview.conflicts.len(), 1);
        assert_eq!(preview.conflicts[0].extension, "foo");
        assert_eq!(preview.conflicts[0].plugin, "解析甲");
        assert_eq!(preview.digest.len(), 64);
        assert!(PluginHost::install_zip(&conflicting, &plugins_dir).is_err());

        let upgrade = tmp.path().join("upgrade.zip");
        write_zip(
            &upgrade,
            &[
                ("plugin.json", parser_manifest_named("解析甲", "2.0.0", &["foo"]).as_bytes()),
                ("x.wasm", EXTRACT_WASM),
            ],
        );
        let preview = PluginHost::inspect_zip(&upgrade, &plugins_dir).unwrap();
        assert_eq!(preview.version_change, VersionChange::Upgrade);
        assert!(preview.conflicts.is_empty());
        assert!(preview.installed.is_some());
    }

    #[test]
    fn startup_skips_a_parser_whose_extension_is_already_claimed() {
        let tmp = TempDir::new("startup-conflict");
        let plugins_dir = tmp.path().join("plugins");
        for name in ["解析甲", "解析乙"] {
            let dir = plugins_dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("plugin.json"),
                parser_manifest_named(name, "1.0.0", &["foo"]),
            )
            .unwrap();
            std::fs::write(dir.join("x.wasm"), EXTRACT_WASM).unwrap();
        }
        let host = PluginHost::load_dir(&plugins_dir);
        assert_eq!(host.parsers.len(), 1);
        let conflicted = host
            .plugins
            .iter()
            .filter(|info| info.conflict.is_some())
            .count();
        assert_eq!(conflicted, 1);
        assert!(host.plugins.iter().any(|info| info.conflict.as_deref().is_some_and(|msg| msg.contains("foo"))));
    }

    #[tokio::test]
    async fn dynamic_panel_is_served_through_the_panel_export() {
        let tmp = TempDir::new("dynamic-panel");
        let manifest = r#"{"name":"动态面板","version":"1.0.0","entry":"x.wasm","apiVersion":2,
            "kind":"panel","permissions":{"storage":true},
            "contributes":{"panels":[{"id":"stats","title":"统计","dynamic":true}]}}"#;
        let wasm = json_returning_wasm(
            "panel",
            r#"{"sections":[{"type":"paragraph","text":"实时内容"},{"type":"keyValue","items":[{"key":"计数","value":"2"}]}]}"#,
        );
        let zip_path = tmp.path().join("pkg.zip");
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", &wasm)],
        );
        let plugins_dir = tmp.path().join("plugins");
        PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join("动态面板"), empty_doc_context()).unwrap();
        let panel = loaded.panel.expect("dynamic panel runtime");
        assert!(panel.has_panel("stats"));
        let sections = panel.sections("stats").await.unwrap();
        assert_eq!(sections.len(), 2);
        assert!(panel.sections("missing").await.is_err());

        let missing_export = r#"{"name":"缺导出","version":"1.0.0","entry":"x.wasm","apiVersion":2,
            "kind":"panel","contributes":{"panels":[{"id":"stats","title":"统计","dynamic":true}]}}"#;
        let zip_path = tmp.path().join("missing.zip");
        write_zip(
            &zip_path,
            &[
                ("plugin.json", missing_export.as_bytes()),
                ("x.wasm", EMPTY_WASM),
            ],
        );
        let error = PluginHost::install_zip(&zip_path, &tmp.path().join("plugins2")).unwrap_err();
        assert!(error.to_string().contains("panel"));
    }

    fn translate_tab_manifest(api_version: u32) -> PluginManifest {
        serde_json::from_value(serde_json::json!({
            "name": "文本翻译",
            "version": "0.1.0",
            "entry": "x.wasm",
            "apiVersion": api_version,
            "kind": "panel",
            "contributes": {
                "panels": [{
                    "id": "text-translate",
                    "title": "文本翻译",
                    "attachTo": "translate",
                    "sections": [{
                        "type": "form",
                        "id": "translate",
                        "behavior": "translate",
                        "fields": [{ "id": "text", "label": "原文", "kind": "textarea" }]
                    }]
                }]
            }
        }))
        .unwrap()
    }

    #[test]
    fn attach_to_and_translate_behavior_require_api_version_4() {
        let error = validate_manifest(&translate_tab_manifest(3)).unwrap_err();
        assert!(error.to_string().contains("apiVersion 4"), "{error}");
        assert!(validate_manifest(&translate_tab_manifest(4)).is_ok());
    }

    #[test]
    fn attach_to_rejects_unknown_host_panel() {
        let mut manifest = translate_tab_manifest(4);
        manifest.contributes.panels[0].attach_to = Some("notes".into());
        let error = validate_manifest(&manifest).unwrap_err();
        assert!(error.to_string().contains("attachTo"), "{error}");
    }

    #[test]
    fn translate_behavior_requires_text_field() {
        let mut manifest = translate_tab_manifest(4);
        manifest.contributes.panels[0].sections = vec![PanelSection::Form {
            id: "translate".into(),
            submit_label: String::new(),
            fields: vec![PanelFormField {
                id: "n".into(),
                label: "数量".into(),
                kind: PanelFieldKind::Number,
                placeholder: String::new(),
                value: None,
                options: vec![],
                required: false,
                min: None,
                max: None,
            }],
            behavior: Some(PanelFormBehavior::Translate),
        }];
        let error = validate_manifest(&manifest).unwrap_err();
        assert!(error.to_string().contains("text or textarea"), "{error}");
    }

    #[test]
    fn translate_behavior_rejected_in_dynamic_panel() {
        let mut manifest = translate_tab_manifest(4);
        manifest.contributes.panels[0].dynamic = true;
        let error = validate_manifest(&manifest).unwrap_err();
        assert!(error.to_string().contains("static"), "{error}");
    }

    #[test]
    fn translate_form_needs_no_action_export_and_is_found_by_host() {
        let tmp = TempDir::new("translate-tab");
        let zip_path = tmp.path().join("pkg.zip");
        let manifest = serde_json::to_string(&translate_tab_manifest(4)).unwrap();
        write_zip(
            &zip_path,
            &[("plugin.json", manifest.as_bytes()), ("x.wasm", EMPTY_WASM)],
        );
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip_path, &plugins_dir).unwrap();
        let loaded =
            PluginHost::load_plugin(&plugins_dir.join(&info.name), empty_doc_context()).unwrap();
        assert!(loaded.service.is_none());
        let panel = loaded.panel.expect("panel runtime");
        assert!(panel.translate_form("text-translate", "translate").is_some());
        assert!(panel.translate_form("text-translate", "other").is_none());
        assert!(panel.translate_form("missing", "translate").is_none());
    }

    #[test]
    fn bundled_text_translate_plugin_mounts_as_tab_not_service() {
        let zip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/text-translate.zip");
        assert!(zip.is_file(), "bundled text-translate plugin is missing: {}", zip.display());
        let tmp = TempDir::new("bundled-text-translate");
        let plugins_dir = tmp.path().join("plugins");
        let info = PluginHost::install_zip(&zip, &plugins_dir).unwrap();
        assert_eq!(info.kind, PluginKind::Panel);
        assert_eq!(info.contributes.panels[0].attach_to.as_deref(), Some("translate"));
        let host = PluginHost::load_dir(&plugins_dir);
        assert!(host.services.is_empty());
        assert_eq!(host.panels.len(), 1);
        assert!(host.panels[0].translate_form("text-translate", "translate").is_some());
    }
}