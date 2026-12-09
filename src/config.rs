use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::theme::ThemeMode;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_true")]
    pub vim_enabled: bool,
    #[serde(default)]
    pub theme: ThemeMode,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            vim_enabled: true,
            theme: ThemeMode::Dark,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    config_file: Option<PathBuf>,
    vimrc_file: Option<PathBuf>,
}

impl ConfigStore {
    pub fn resolve(custom_vimrc: Option<PathBuf>) -> Self {
        let base_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
            .or_else(dirs::config_dir)
            .map(|d| d.join("tree_editor_tui"));

        let config_file = base_dir.as_ref().map(|d| d.join("config.toml"));
        let vimrc_file = custom_vimrc.or_else(|| base_dir.map(|d| d.join("vimrc")));

        Self {
            config_file,
            vimrc_file,
        }
    }

    /// テスト用：ファイルシステムへ一切読み書きしないインメモリストア
    pub fn in_memory() -> Self {
        Self {
            config_file: None,
            vimrc_file: None,
        }
    }

    pub fn load_config(&self) -> AppConfig {
        let Some(path) = &self.config_file else {
            return AppConfig::default();
        };
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_config(&self, cfg: &AppConfig) {
        let Some(path) = &self.config_file else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(serialized) = toml::to_string_pretty(cfg) {
            let _ = fs::write(path, serialized);
        }
    }

    pub fn load_vimrc(&self) -> String {
        let Some(path) = &self.vimrc_file else {
            return String::new();
        };
        fs::read_to_string(path).unwrap_or_default()
    }

    pub fn save_vimrc(&self, content: &str) {
        let Some(path) = &self.vimrc_file else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, content);
    }
}
