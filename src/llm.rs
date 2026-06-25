use crate::config::ApiConfig;
use anyhow::{Result, bail};
use serde_json::{json, Value};
use reqwest::Client;
use std::fs;

pub async fn call_llm(
    client: &Client,
    config: &ApiConfig,
    api_key: &str,
    system_prompt: &str,
    user_content: &str,
    debug: bool,
    batch_idx: usize
) -> Result<String> {
    // Prepare the full prompt text based on provider style
    let (request_body, full_debug_text) = match config.provider.as_str() {
        "Gemini" => {
            // FIXED: Removed unused 'url' variable definition here
            // It is defined later when actually making the request
            let full_text = format!("{}\n\n{}", system_prompt, user_content);
            
            let body = json!({
                "contents": [{
                    "parts": [{ "text": full_text }]
                }]
            });
            
            (body, full_text)
        },
        "Groq" | "OpenAI" => {
            let body = json!({
                "model": config.model,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_content }
                ]
            });
            
            let debug_text = format!("--- SYSTEM PROMPT ---\n{}\n\n--- USER PROMPT ---\n{}", system_prompt, user_content);
            (body, debug_text)
        },
        _ => bail!("Unknown provider: {}", config.provider),
    };

    // 1. SAVE DEBUG PROMPT (Pre-flight)
    if debug {
        fs::create_dir_all("./debug")?;
        fs::write(format!("./debug/batch_{}_prompt.txt", batch_idx), &full_debug_text)?;
    }

    // 2. SEND REQUEST
    let resp = match config.provider.as_str() {
        "Gemini" => {
             // We define and use 'url' here, where it is actually needed
             let url = format!("{}?key={}", config.endpoint, api_key);
             client.post(&url).json(&request_body).send().await?
        },
        _ => {
             client.post(&config.endpoint)
                .header("Authorization", format!("Bearer {}", api_key))
                .json(&request_body)
                .send()
                .await?
        }
    };

    if !resp.status().is_success() {
        let err_text = resp.text().await?;
        bail!("API Error: {}", err_text);
    }

    let json: Value = resp.json().await?;

    // 3. EXTRACT RESPONSE
    let response_text = match config.provider.as_str() {
        "Gemini" => {
            match json["candidates"][0]["content"]["parts"][0]["text"].as_str() {
                Some(text) => text.to_string(),
                None => {
                    // Surface the real reason (safety block, MAX_TOKENS, empty
                    // candidates, etc.) so retries/fallback have useful context.
                    let reason = json["candidates"][0]["finishReason"]
                        .as_str()
                        .or_else(|| json["promptFeedback"]["blockReason"].as_str())
                        .unwrap_or("unknown");
                    bail!("Gemini returned no text (reason: {}). Response: {}", reason, json);
                }
            }
        },
        "Groq" | "OpenAI" => {
            json["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid API response structure"))?
                .to_string()
        },
        _ => bail!("Unknown provider logic for extraction"),
    };

    // 4. SAVE DEBUG RESPONSE (Post-flight)
    if debug {
        fs::write(format!("./debug/batch_{}_response.txt", batch_idx), &response_text)?;
    }
    
    Ok(response_text)
}