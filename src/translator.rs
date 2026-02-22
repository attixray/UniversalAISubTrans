use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use std::collections::HashMap;
use std::path::{PathBuf, Path};
use std::time::Duration;
use tokio::time::sleep;
use std::fs;

use crate::config::AppConfig;
use crate::srt::{SrtFile, SubtitleBlock, parse_response};
use crate::lang;
use crate::llm;

/// Spec Section 5: Core Translation Logic
/// Core translation loop featuring the Sliding Window mechanism and Resume Cache.
pub async fn translate_srt(
    input_path: &Path,
    output_path_override: Option<PathBuf>,
    target_lang: &str,
    config: &AppConfig,
    provider_nick: &str,
    _make_glossary: bool, // Passed from CLI, can be expanded later
    debug: bool
) -> Result<Option<String>> {
    
    let api_config = config.api_configs.iter()
        .find(|c| c.nicks.contains(&provider_nick.to_string()))
        .with_context(|| format!("Provider nick '{}' not found in configuration.", provider_nick))?;
        
    let api_key = config.api_keys.get(provider_nick).context("API key missing for provider")?;

    let srt_file = SrtFile::parse(input_path)?;
    let total_blocks = srt_file.blocks.len();
    if total_blocks == 0 {
        bail!("No subtitle blocks found in file.");
    }

    // Spec 5.3: Update UI & Cache (Caching & Interruption Handling)
    let cache_path = input_path.with_extension(format!("{}.cache", target_lang));
    let mut processed_map: HashMap<usize, String> = HashMap::new();
    let mut language_votes: HashMap<String, usize> = HashMap::new();

    // Restore from cache if available
    if cache_path.exists() {
        if let Ok(cached_srt) = SrtFile::parse(&cache_path) {
            for block in cached_srt.blocks {
                processed_map.insert(block.id, block.text);
            }
        }
    }

    // Spec 4.1: The Sliding Window Context
    let batch_size = api_config.batch_size;
    let overlap = api_config.window_overlap;
    let mut current_idx = 0;

    let pb = ProgressBar::new(total_blocks as u64);
    pb.set_style(ProgressStyle::default_bar()
        .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({eta})")?
        .progress_chars("#>-"));

    pb.set_position(processed_map.len() as u64);

    while current_idx < total_blocks {
        let end_idx = (current_idx + batch_size).min(total_blocks);
        let context_start = current_idx.saturating_sub(overlap);

        // Skip batch if completely satisfied by cache
        let mut all_cached = true;
        for i in current_idx..end_idx {
            if !processed_map.contains_key(&srt_file.blocks[i].id) {
                all_cached = false;
                break;
            }
        }

        if all_cached {
            current_idx = end_idx;
            pb.set_position(current_idx as u64);
            continue;
        }

        // Spec 5.3: Build Context Prompt (Sliding Window)
        let mut user_content = String::new();
        if context_start < current_idx {
            user_content.push_str("--- PREVIOUS CONTEXT (DO NOT TRANSLATE) ---\n");
            for i in context_start..current_idx {
                let block = &srt_file.blocks[i];
                user_content.push_str(&format!("[[{}]] {}\n{}\n\n", block.id, block.time_line, block.text));
            }
            user_content.push_str("--- NEW SUBTITLES TO TRANSLATE ---\n");
        }
        for i in current_idx..end_idx {
            let block = &srt_file.blocks[i];
            user_content.push_str(&format!("[[{}]] {}\n{}\n\n", block.id, block.time_line, block.text));
        }

        // Spec 7.1: Resolve Target Language for prompt injection
        let target_lang_name = lang::resolve_language(target_lang);

        // Spec 3.3: Construct Prompt with injection
        let system_prompt = api_config.translation_prompt
            .replace("{TargetLanguage}", &target_lang_name)
            .replace("{GlossaryPrompt}", ""); 

        // Spec 4.3: Smart Partial-Batch Recovery (Retry Loop)
        let mut attempt = 0;
        let max_retries = 3; 
        let mut success = false;

        while attempt < max_retries {
            sleep(Duration::from_millis(api_config.rate_limit_delay)).await;

            match llm::call_llm(api_config, api_key, &system_prompt, &user_content, debug, current_idx).await {
                Ok(response_text) => {
                    let mut batch_map = parse_response(&response_text);
                    
                    // Spec 5.3: Source Detection via ID [[99999999]]
                    if let Some(lang) = batch_map.remove(&99999999) {
                        let weight = end_idx - current_idx;
                        *language_votes.entry(lang.trim().to_string()).or_insert(0) += weight;
                    }

                    // Spec 4.3: Smart Partial-Batch Recovery logic
                    let mut missing = 0;
                    for i in current_idx..end_idx {
                        let block_id = srt_file.blocks[i].id;
                        if let Some(translated_text) = batch_map.remove(&block_id) {
                            processed_map.insert(block_id, translated_text);
                        } else {
                            missing += 1;
                        }
                    }

                    if missing == 0 {
                        success = true;
                        break;
                    } else {
                        if debug {
                            println!("Warning: Missing {} translations in batch {}-{}. Retrying...", missing, current_idx, end_idx);
                        }
                        attempt += 1;
                    }
                },
                Err(e) => {
                    if debug {
                        println!("Error on batch {}-{}: {}. Retrying...", current_idx, end_idx, e);
                    }
                    attempt += 1;
                    sleep(Duration::from_millis(5000)).await;
                }
            }
        }

        if !success {
            bail!("Failed to translate batch {}-{} after {} attempts. Check your API provider.", current_idx, end_idx, max_retries);
        }

        // Save Cache after each successful batch
        let mut cache_blocks = Vec::new();
        for block in &srt_file.blocks {
            if let Some(trans_text) = processed_map.get(&block.id) {
                cache_blocks.push(SubtitleBlock {
                    id: block.id,
                    time_line: block.time_line.clone(),
                    text: trans_text.clone(),
                });
            }
        }
        let cache_file = SrtFile { blocks: cache_blocks };
        cache_file.save(&cache_path)?;

        current_idx = end_idx;
        pb.set_position(current_idx as u64);
    }

    pb.finish_with_message("Translation completed!");

    // Spec 6.2: Determine Final Output Path based on Output Mode and Language Votes
    let detected_source = language_votes.into_iter().max_by_key(|(_, v)| *v).map(|(k, _)| k);

    // Finalize Blocks maintaining original IDs and timelines
    let mut final_blocks = Vec::new();
    for block in srt_file.blocks {
        let text = processed_map.get(&block.id).cloned().unwrap_or(block.text);
        final_blocks.push(SubtitleBlock {
            id: block.id,
            time_line: block.time_line,
            text,
        });
    }

    let final_output_path = if let Some(override_path) = output_path_override {
        // Spec 6.1: Plugin Mode Output Generation
        // Force the provided output path, overwriting any existing file.
        override_path
    } else {
        // Spec 6.2: Standalone Mode (Intelligent Replacement)
        let mut path = input_path.to_path_buf();
        let original_filename = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut final_name = String::new();
        
        if let Some(ref source_lang) = detected_source {
            let possible_codes = lang::get_possible_codes(source_lang);
            let mut replaced = false;
            
            // Try to match and replace `.eng.srt` -> `.hun.srt`
            if let Some(idx) = original_filename.rfind('.') {
                let (base_without_ext, ext) = original_filename.split_at(idx);
                for code in &possible_codes {
                    let suffix = format!(".{}", code);
                    if base_without_ext.to_lowercase().ends_with(&suffix.to_lowercase()) {
                        let new_base = &base_without_ext[..base_without_ext.len() - suffix.len()];
                        final_name = format!("{}.{}{}", new_base, target_lang, ext);
                        replaced = true;
                        break;
                    }
                }
                
                // If it was just `movie.srt` with no matching language code
                if !replaced {
                    final_name = format!("{}.{}{}", base_without_ext, target_lang, ext);
                }
            } else {
                final_name = format!("{}.{}", original_filename, target_lang);
            }
        } else {
            // Fallback if the LLM failed to detect/provide a source language code
            if let Some(idx) = original_filename.rfind('.') {
                let (base, ext) = original_filename.split_at(idx);
                final_name = format!("{}.{}{}", base, target_lang, ext);
            } else {
                final_name = format!("{}.{}", original_filename, target_lang);
            }
        }
        
        path.set_file_name(final_name);
        find_unique_filename(path)
    };

    let final_srt = SrtFile { blocks: final_blocks };
    final_srt.save(&final_output_path)?;
    
    // Spec 6.3: Cleanup cache file after a successful save
    fs::remove_file(cache_path).ok();
    
    println!("Saved to: {:?}", final_output_path);

    Ok(detected_source)
}

/// Spec 6.3: Standalone Mode rule: Do not overwrite existing files, auto-increment instead.
pub fn find_unique_filename(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }

    let mut counter = 1;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_string();
    let parent = path.parent().unwrap();

    loop {
        let new_name = format!("{} ({}).{}", stem, counter, extension);
        let mut new_path = parent.to_path_buf();
        new_path.push(new_name);

        if !new_path.exists() {
            return new_path;
        }
        counter += 1;
    }
}