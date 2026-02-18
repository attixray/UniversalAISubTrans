use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use anyhow::{Result, Context}; // Added Context
use std::fs;
use std::env;

#[derive(Debug, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(rename = "DefaultProviderNick")]
    pub default_provider_nick: String,
    #[serde(rename = "DefaultTargetLanguage")]
    pub default_target_language: String,
    #[serde(rename = "ApiConfigs")]
    pub api_configs: Vec<ApiConfig>,
    
    #[serde(skip)]
    pub api_keys: HashMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiConfig {
    #[serde(rename = "Nick")]
    pub nick: String,
    #[serde(rename = "Provider")]
    pub provider: String,
    #[serde(rename = "Endpoint")]
    pub endpoint: String,
    #[serde(rename = "Model")]
    pub model: String,
    
    // CHANGED: Wrapped in Option so old config files don't crash the app immediately
    #[serde(rename = "MakeGlossaryPrompt")]
    pub make_glossary_prompt: Option<String>,

    #[serde(rename = "TranslationPrompt")]
    pub translation_prompt: String,
    #[serde(rename = "BatchSize")]
    pub batch_size: usize,
    #[serde(rename = "WindowOverlap")]
    pub window_overlap: usize,
    #[serde(rename = "RateLimitDelay")]
    pub rate_limit_delay: u64,
}

#[derive(Deserialize)]
struct ApiKeysFile {
    #[serde(flatten)]
    keys: HashMap<String, String>,
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        let mut path = env::current_exe()?;
        path.pop(); 
        path.push("uaist_settings.json");

        let content = fs::read_to_string(&path)
            .map_err(|_| anyhow::anyhow!("Could not find 'uaist_settings.json'. Please ensure it is in the same folder as the executable."))?;
        
        // CHANGED: Better error context for JSON parsing
        let config: AppConfig = serde_json::from_str(&content)
            .with_context(|| format!("Failed to parse 'uaist_settings.json'. \nTip: Check if all brackets {{}} are closed, commas are correct, and all required fields are present.\nFile: {:?}", path))?;
            
        Ok(config)
    }

    pub fn merge_api_keys(&mut self) -> Result<()> {
        let mut path = env::current_exe()?;
        path.pop();
        path.push("uaist_api_keys.json");

        if path.exists() {
            let content = fs::read_to_string(&path)
                .with_context(|| "Failed to read 'uaist_api_keys.json'.")?;
            
            let key_file: ApiKeysFile = serde_json::from_str(&content)
                .with_context(|| "Failed to parse 'uaist_api_keys.json'. Check JSON syntax.")?;
                
            self.api_keys = key_file.keys;
        }
        Ok(())
    }
}