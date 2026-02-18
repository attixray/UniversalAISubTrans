use crate::config::ApiConfig;
use anyhow::{Result, bail};
use serde_json::{json, Value};
use reqwest::Client;

pub async fn call_llm(config: &ApiConfig, api_key: &str, system_prompt: &str, user_content: &str) -> Result<String> {
    let client = Client::new();

    match config.provider.as_str() {
        "Gemini" => {
            // Gemini Format
            // URL?key=API_KEY
            let url = format!("{}?key={}", config.endpoint, api_key);
            
            // Construct combined prompt (Gemini often prefers System Instructions separately or just merged)
            // Using 2.5 flash, we can put system instruction in context or just prepend.
            // For simplicity and compatibility: Prepend system prompt to user part.
            let full_text = format!("{}\n\n{}", system_prompt, user_content);

            let body = json!({
                "contents": [{
                    "parts": [{ "text": full_text }]
                }]
            });

            let resp = client.post(&url)
                .json(&body)
                .send()
                .await?;

            if !resp.status().is_success() {
                let err_text = resp.text().await?;
                bail!("Gemini API Error: {}", err_text);
            }

            let json: Value = resp.json().await?;
            // Extract text: candidates[0].content.parts[0].text
            let text = json["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid Gemini response structure"))?;
            
            Ok(text.to_string())
        },
        "Groq" | "OpenAI" => {
            // Standard Chat Completion
            let body = json!({
                "model": config.model,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_content }
                ]
            });

            let resp = client.post(&config.endpoint)
                .header("Authorization", format!("Bearer {}", api_key))
                .json(&body)
                .send()
                .await?;

            if !resp.status().is_success() {
                let err_text = resp.text().await?;
                bail!("API Error: {}", err_text);
            }

            let json: Value = resp.json().await?;
            let text = json["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid API response structure"))?;
            
            Ok(text.to_string())
        },
        _ => bail!("Unknown provider: {}", config.provider),
    }
}