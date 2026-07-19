use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default = "default_api_key")]
    pub api_key: String,
    #[serde(default)]
    pub gemini_api_key: String,
    #[serde(default)]
    pub siliconflow_api_key: String,
    #[serde(default)]
    pub aliyun_api_key: String,
    #[serde(default)]
    pub aliyun_workspace_id: String,
    #[serde(default = "default_model")]
    pub model: String,
    /// User-added model IDs, grouped by provider.
    #[serde(default)]
    pub custom_models: HashMap<String, Vec<String>>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
    #[serde(default = "default_sound_enabled")]
    pub sound_enabled: bool,
    #[serde(default)]
    pub overlay_rx: Option<f64>,
    #[serde(default)]
    pub overlay_ry: Option<f64>,
    /// Custom vocabulary for Whisper prompt (names, terms, etc.)
    /// Only used with OpenAI provider
    #[serde(default)]
    pub custom_vocabulary: String,
    /// Maximum number of history entries to keep (0 = unlimited)
    #[serde(default = "default_history_limit")]
    pub history_limit: u32,
}

fn default_history_limit() -> u32 {
    100 // Default to 100 entries
}

fn default_provider() -> String {
    "openai".to_string()
}
fn default_api_key() -> String {
    String::new()
}
fn default_model() -> String {
    "gpt-4o-transcribe".to_string()
}
fn default_language() -> String {
    "auto".to_string()
}
fn default_shortcut() -> String {
    String::new()
}
fn default_sound_enabled() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            provider: default_provider(),
            api_key: default_api_key(),
            gemini_api_key: String::new(),
            siliconflow_api_key: String::new(),
            aliyun_api_key: String::new(),
            aliyun_workspace_id: String::new(),
            model: default_model(),
            custom_models: HashMap::new(),
            language: default_language(),
            shortcut: default_shortcut(),
            sound_enabled: default_sound_enabled(),
            overlay_rx: None,
            overlay_ry: None,
            custom_vocabulary: String::new(),
            history_limit: default_history_limit(),
        }
    }
}

fn settings_path() -> PathBuf {
    crate::data_dir().join("settings.json")
}

pub fn get_settings() -> AppSettings {
    let path = settings_path();
    match std::fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str::<AppSettings>(&content).unwrap_or_default(),
        Err(_) => AppSettings::default(),
    }
}

pub fn save_settings(settings: &AppSettings) {
    let dir = crate::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("settings.json");
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(&path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::AppSettings;

    #[test]
    fn legacy_settings_default_to_no_custom_models() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"provider":"openai","model":"whisper-1"}"#).unwrap();

        assert_eq!(settings.model, "whisper-1");
        assert!(settings.custom_models.is_empty());
    }
}
