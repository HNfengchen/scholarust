use scholarust_core::Library;
use scholarust_plugin_host::{DocContext, LoadedMiddleware, LoadedPanel, LoadedParser, PluginInfo};
use scholarust_translate::{OpenAIConfig, ServiceRegistry};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub target_lang: String,
    pub service: String,
    pub openai_endpoint: String,
    pub openai_model: String,
    pub openai_key: String,
    pub theme: String,
    pub sidebar_floating: bool,
    pub sidebar_auto_close: bool,
    pub sidebar_width: u32,
    pub default_view_mode: String,
    pub reading_font_size: u32,
    pub reading_line_height: f32,
    pub reading_max_width: String,
    pub reading_font_family: String,
    pub show_translation_by_default: bool,
    pub auto_translate_selection: bool,
    pub auto_open_translate_panel: bool,
    pub batch_concurrency: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target_lang: "zh-CN".into(),
            service: "google".into(),
            openai_endpoint: "https://api.openai.com/v1".into(),
            openai_model: "gpt-4o-mini".into(),
            openai_key: String::new(),
            theme: "system".into(),
            sidebar_floating: false,
            sidebar_auto_close: true,
            sidebar_width: 240,
            default_view_mode: "original".into(),
            reading_font_size: 17,
            reading_line_height: 1.85,
            reading_max_width: "standard".into(),
            reading_font_family: "sans".into(),
            show_translation_by_default: true,
            auto_translate_selection: true,
            auto_open_translate_panel: true,
            batch_concurrency: 3,
        }
    }
}

impl Settings {
    pub fn load(file: &Path) -> Self {
        let mut settings: Self = std::fs::read_to_string(file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // The local model service was renamed from a model-specific id to a
        // generic one; migrate previously saved selections.
        if settings.service == "hy-mt2" {
            settings.service = "local-llm".into();
        }
        settings.sanitized()
    }

    pub fn sanitized(mut self) -> Self {
        if !matches!(self.theme.as_str(), "system" | "light" | "dark" | "sepia") {
            self.theme = "system".into();
        }
        self.sidebar_width = self.sidebar_width.clamp(180, 420);
        if !matches!(self.default_view_mode.as_str(), "original" | "reading") {
            self.default_view_mode = "original".into();
        }
        self.reading_font_size = self.reading_font_size.clamp(14, 24);
        if !self.reading_line_height.is_finite() {
            self.reading_line_height = 1.85;
        } else {
            self.reading_line_height = self.reading_line_height.clamp(1.4, 2.4);
        }
        if !matches!(
            self.reading_max_width.as_str(),
            "narrow" | "standard" | "wide" | "full"
        ) {
            self.reading_max_width = "standard".into();
        }
        if !matches!(self.reading_font_family.as_str(), "sans" | "serif") {
            self.reading_font_family = "sans".into();
        }
        self.batch_concurrency = self.batch_concurrency.clamp(1, 6);
        self
    }

    pub fn save(&self, file: &Path) -> anyhow::Result<()> {
        let clean = self.clone().sanitized();
        std::fs::write(file, serde_json::to_string_pretty(&clean)?)?;
        Ok(())
    }

    pub fn to_openai_config(&self) -> OpenAIConfig {
        OpenAIConfig {
            endpoint: self.openai_endpoint.clone(),
            model: self.openai_model.clone(),
            key: self.openai_key.clone(),
        }
    }
}

pub struct AppState {
    pub library: Mutex<Library>,
    pub registry: RwLock<ServiceRegistry>,
    pub settings: RwLock<Settings>,
    pub openai_config: Arc<RwLock<OpenAIConfig>>,
    pub plugins: Mutex<Vec<PluginInfo>>,
    /// Enabled parser plugins, matched by the extension they claim.
    pub parsers: Mutex<Vec<LoadedParser>>,
    /// Enabled plugins that serve dynamic panels.
    pub plugin_panels: Mutex<Vec<LoadedPanel>>,
    /// Enabled plugins that post-process every translation result.
    pub middlewares: Mutex<Vec<LoadedMiddleware>>,
    /// Read-only document snapshot exposed to plugins that declare `docRead`.
    pub plugin_docs: DocContext,
    pub data_dir: PathBuf,
    pub model: Arc<crate::model::ModelManager>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_deserialize_with_ui_defaults() {
        let legacy = r#"{"targetLang":"en","service":"hy-mt2","openaiEndpoint":"https://x","openaiModel":"m","openaiKey":"k"}"#;
        let tmp = std::env::temp_dir().join(format!("scholarust-settings-{}.json", std::process::id()));
        std::fs::write(&tmp, legacy).unwrap();
        let loaded = Settings::load(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(loaded.target_lang, "en");
        assert_eq!(loaded.service, "local-llm");
        assert_eq!(loaded.theme, "system");
        assert!(!loaded.sidebar_floating);
        assert!(loaded.sidebar_auto_close);
        assert_eq!(loaded.sidebar_width, 240);
        assert_eq!(loaded.default_view_mode, "original");
        assert_eq!(loaded.reading_font_size, 17);
        assert_eq!(loaded.reading_max_width, "standard");
        assert_eq!(loaded.reading_font_family, "sans");
        assert!(loaded.show_translation_by_default);
        assert!(loaded.auto_translate_selection);
        assert!(loaded.auto_open_translate_panel);
        assert_eq!(loaded.batch_concurrency, 3);
    }

    #[test]
    fn sanitized_clamps_invalid_settings_values() {
        let dirty = Settings {
            theme: "neon".into(),
            sidebar_width: 9999,
            default_view_mode: "bogus".into(),
            reading_font_size: 4,
            reading_line_height: f32::NAN,
            reading_max_width: "huge".into(),
            reading_font_family: "comic".into(),
            batch_concurrency: 0,
            ..Settings::default()
        };
        let clean = dirty.sanitized();
        assert_eq!(clean.theme, "system");
        assert_eq!(clean.sidebar_width, 420);
        assert_eq!(clean.default_view_mode, "original");
        assert_eq!(clean.reading_font_size, 14);
        assert!((clean.reading_line_height - 1.85).abs() < 1e-5);
        assert_eq!(clean.reading_max_width, "standard");
        assert_eq!(clean.reading_font_family, "sans");
        assert_eq!(clean.batch_concurrency, 1);
    }
}