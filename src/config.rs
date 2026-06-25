use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use anyhow::{Result, Context};
use std::fs;
use std::env;

#[derive(Debug, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(rename = "DefaultProviderNick")]
    pub default_provider_nick: String,
    #[serde(rename = "DefaultTargetLanguage")]
    pub default_target_language: String,
    
    // In TOML, this maps to [[ApiConfigs]]
    #[serde(rename = "ApiConfigs")]
    pub api_configs: Vec<ApiConfig>,
    
    #[serde(skip)]
    pub api_keys: HashMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiConfig {
    #[serde(rename = "Nicks")]
    pub nicks: Vec<String>,
    
    #[serde(rename = "Provider")]
    pub provider: String,
    #[serde(rename = "Endpoint")]
    pub endpoint: String,
    #[serde(rename = "Model")]
    pub model: String,

    // Auto-fallback: ordered list of OTHER provider nicks to try when this
    // provider exhausts its retries on a batch (e.g. quota/5xx/429 errors).
    // Only the primary provider's Fallbacks list is used (no nested chains).
    #[serde(rename = "Fallbacks")]
    pub fallbacks: Option<Vec<String>>,

    // If true (default), once we fall back to another provider we stay on it for
    // the rest of the file. If false, every new batch retries the primary first.
    #[serde(rename = "StickyFallback")]
    pub sticky_fallback: Option<bool>,

    #[serde(rename = "MakeGlossaryPrompt")]
    pub make_glossary_prompt: Option<String>,

    // Optional character limit for glossary generation
    // Useful for providers with smaller context windows (like Groq/Llama)
    #[serde(rename = "GlossaryContextLimit")]
    pub glossary_context_limit: Option<usize>,

    // NEW FIELDS: Configurable retry logic per type
    #[serde(rename = "GlossaryMaxRetries")]
    pub glossary_max_retries: Option<usize>,

    #[serde(rename = "GlossaryRetryDelay")]
    pub glossary_retry_delay: Option<u64>,

    #[serde(rename = "TranslationMaxRetries")]
    pub translation_max_retries: Option<usize>,

    #[serde(rename = "TranslationRetryDelay")]
    pub translation_retry_delay: Option<u64>,

    #[serde(rename = "TranslationPrompt")]
    pub translation_prompt: String,
    #[serde(rename = "BatchSize")]
    pub batch_size: usize,
    #[serde(rename = "WindowOverlap")]
    pub window_overlap: usize,
    #[serde(rename = "RateLimitDelay")]
    pub rate_limit_delay: u64,
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        let mut path = env::current_exe()?;
        path.pop(); 
        path.push("uaist_settings.toml");

        let content = fs::read_to_string(&path)
            .map_err(|_| anyhow::anyhow!("Could not find 'uaist_settings.toml'. Please ensure it is in the same folder as the executable."))?;
        
        let config: AppConfig = toml::from_str(&content)
            .with_context(|| format!("Failed to parse 'uaist_settings.toml'. \nTip: Check for syntax errors (e.g. unclosed strings).\nFile: {:?}", path))?;
            
        Ok(config)
    }

    pub fn merge_api_keys(&mut self) -> Result<()> {
        let mut path = env::current_exe()?;
        path.pop();
        path.push("uaist_api_keys.toml");

        if path.exists() {
            let content = fs::read_to_string(&path)
                .with_context(|| "Failed to read 'uaist_api_keys.toml'.")?;
            
            let keys: HashMap<String, String> = toml::from_str(&content)
                .with_context(|| "Failed to parse 'uaist_api_keys.toml'. Ensure format is 'nick = \"key\"'.")?;
                
            self.api_keys = keys;
        }
        Ok(())
    }
}