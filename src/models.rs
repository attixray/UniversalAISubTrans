use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppConfig {
    #[serde(rename = "DefaultProviderNick")]
    pub default_provider_nick: String,
    #[serde(rename = "DefaultTargetLanguage")]
    pub default_target_language: String,
    #[serde(rename = "ApiConfigs")]
    pub api_configs: Vec<ApiConfig>,
    #[serde(rename = "Glossary", default)]
    pub glossary: HashMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiConfig {
    #[serde(rename = "Nick")]
    pub nick: String,
    #[serde(rename = "Provider")]
    pub provider: String,
    #[serde(rename = "Endpoint")]
    pub endpoint: String,
    #[serde(rename = "ApiKey")]
    pub api_key: Option<String>,
    #[serde(rename = "Model")]
    pub model: String,
    #[serde(rename = "TranslationPrompt")]
    pub translation_prompt: String,
    #[serde(rename = "BatchSize")]
    pub batch_size: usize,
    #[serde(rename = "WindowOverlap")] // Itt van külön minden LLM-hez
    pub window_overlap: usize,
    #[serde(rename = "RateLimitDelay")]
    pub rate_limit_delay: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiKeys {
    #[serde(flatten)]
    pub keys: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SrtBlock {
    pub id: u32,
    pub timestamp: String,
    pub text: String,
}