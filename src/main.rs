mod config;
mod llm;
mod srt;
mod lang;

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};
use std::path::{PathBuf, Path};
use std::time::Duration;
use tokio::time::sleep;
use std::collections::HashMap;
use glob::{glob_with, MatchOptions};
use std::fs;
use serde::{Deserialize, Serialize};
use std::process::Command;

use crate::config::{AppConfig, ApiConfig};
use crate::srt::{SrtFile, parse_response};

// --- v4.0 Plugin Data Structures ---

#[derive(Deserialize, Debug)]
struct PluginTranslateData {
    media_path: String,
    ffmpeg_path: String,
    target_language: String,
    preferred_source_languages: Vec<String>,
    duration_seconds: u64,
    forced_sub_detection_threshold: u64,
    streams: Vec<StreamInfo>,
}

#[derive(Deserialize, Debug)]
struct StreamInfo {
    index: i32,
    language: Option<String>,
    // codec is optionally tracked, but ffmpeg extraction is blind to it here
    _codec: Option<String>, 
    is_external: bool,
    path: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Debug)]
struct UaistState {
    used_source_file: Option<String>,
    source_language_detected: Option<String>,
    completed_translations: Vec<String>,
}

// --- CLI Arguments ---

/// Universal AI Subtitle Translator
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Hidden argument for headless Emby/Jellyfin/Plex integration
    #[arg(long = "pluginmode", hide = true)]
    plugin_mode: Option<String>,

    /// Input SRT file paths or glob patterns (e.g. *.srt)
    #[arg()]
    input_files: Vec<String>,

    /// Override the default provider
    #[arg(short = 'w', long = "with")]
    provider_nick: Option<String>,

    /// Override the default target language
    #[arg(short = 'l', long = "lang")]
    target_language: Option<String>,

    /// Create a glossary prompt before translating
    #[arg(long = "makeglossary", short = 'm')] 
    make_glossary: bool,

    /// Enable debug mode (saves prompts/responses to ./debug/)
    #[arg(long = "debug")]
    debug: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    // 1. App Header
    println!("Universal AI Subtitle Translator v4.0");
    println!("--------------------------------------");

    // 2. Parse CLI Arguments
    let args = Args::parse();

    // 3. Load Configurations
    let mut config = AppConfig::load()?;
    config.merge_api_keys()?;

    let provider_nick = args.provider_nick.clone().unwrap_or(config.default_provider_nick.clone());
    let api_config = config.api_configs.iter().find(|c| c.nicks.contains(&provider_nick)).cloned()
        .ok_or_else(|| anyhow!("Provider '{}' not found in settings.", provider_nick))?;
    
    let api_key = config.api_keys.get(&provider_nick)
        .ok_or_else(|| anyhow!("API Key for '{}' not found. Please add it to uaist_api_keys.toml", provider_nick))?.clone();

    // 4. Branch Logic: Plugin Mode vs Standalone Mode
    if let Some(plugin_json) = &args.plugin_mode {
        println!("Running in Plugin Mode...");
        // Any error here will naturally result in a non-zero exit code (Exit Code 1)
        run_plugin_mode(plugin_json, &api_config, &api_key, &args).await?;
        return Ok(());
    }

    // 5. Standalone Execution (Original Behavior)
    if args.input_files.is_empty() {
        bail!("No input files provided. Use --help for usage.");
    }

    let target_lang_code = args.target_language.clone().unwrap_or(config.default_target_language.clone());
    let target_lang_resolved = lang::resolve_language(&target_lang_code);
    println!("Target Language: {} ({})", target_lang_resolved, target_lang_code);
    println!("Provider: {} ({})", api_config.provider, provider_nick);

    for pattern in &args.input_files {
        for entry in glob_with(pattern, MatchOptions::default())? {
            match entry {
                Ok(path) => {
                    if let Err(e) = process_srt_file(&path, &target_lang_resolved, &target_lang_code, &api_config, &api_key, &args, None).await {
                        eprintln!("Error processing {:?}: {}", path, e);
                    }
                },
                Err(e) => eprintln!("Glob error: {}", e),
            }
        }
    }

    Ok(())
}

// --- Plugin Mode Core Logic ---

async fn run_plugin_mode(json_path: &str, api_config: &ApiConfig, api_key: &str, args: &Args) -> Result<()> {
    let json_content = fs::read_to_string(json_path).context("Failed to read plugin json")?;
    let data: PluginTranslateData = serde_json::from_str(&json_content).context("Failed to parse plugin json")?;

    let media_path = PathBuf::from(&data.media_path);
    let dir = media_path.parent().unwrap_or_else(|| Path::new(""));
    let base_name = media_path.file_stem().unwrap_or_default().to_string_lossy().to_string();

    // Load or initialize state
    let state_path = dir.join(format!("{}.uaist.state", base_name));
    let mut state: UaistState = if state_path.exists() {
        let state_content = fs::read_to_string(&state_path).unwrap_or_default();
        serde_json::from_str(&state_content).unwrap_or_default()
    } else {
        UaistState::default()
    };

    let target_lang_resolved = lang::resolve_language(&data.target_language);

    // Fast Exit 1: Check if state marks this language as completed
    if state.completed_translations.iter().any(|l| l.eq_ignore_ascii_case(&data.target_language)) {
        println!("Target language '{}' already completed in state.", data.target_language);
        return Ok(()); // Exits with 0
    }

    // Fast Exit 2: Check if physical target file already exists
    let output_filename = format!("{}.{}.srt", base_name, data.target_language);
    let output_path = dir.join(&output_filename);
    if output_path.exists() {
        println!("Physical target file already exists.");
        // Update state to track it for future runs
        state.completed_translations.push(data.target_language.clone());
        let state_json = serde_json::to_string_pretty(&state)?;
        fs::write(&state_path, state_json)?;
        return Ok(()); // Exits with 0
    }

    // Determine the source file (reuse or extract)
    let source_srt_path = if let Some(ref source_file) = state.used_source_file {
        let p = dir.join(source_file);
        if p.exists() {
            Some(p)
        } else { None }
    } else { None };

    let final_source_path = if let Some(p) = source_srt_path {
        println!("Using preserved source: {:?}", p.file_name().unwrap_or_default());
        p
    } else {
        println!("No preserved source found. Extracting streams via FFmpeg...");
        let mut temp_files = Vec::new(); // Store (path, language)
        
        for stream in &data.streams {
            let temp_path = dir.join(format!("{}.temp_{}.srt", base_name, stream.index));
            let mut cmd = Command::new(&data.ffmpeg_path);
            cmd.arg("-y"); // Overwrite if exists

            if stream.is_external {
                if let Some(ext_path) = &stream.path {
                    // Extracting/Converting external non-srt files (or simply copying .srt via ffmpeg for uniformity)
                    cmd.arg("-i").arg(ext_path).arg(&temp_path);
                } else { continue; }
            } else {
                // Extracting embedded MKV streams
                cmd.arg("-i").arg(&data.media_path)
                   .arg("-map").arg(format!("0:{}", stream.index))
                   .arg(&temp_path);
            }

            let output = cmd.output().context("Failed to execute FFmpeg")?;
            if output.status.success() && temp_path.exists() {
                temp_files.push((temp_path, stream.language.clone().unwrap_or_else(|| "und".to_string())));
            }
        }

        // Smart Filtering (Forced Subtitle Detection based on file size threshold)
        let min_size = ((data.duration_seconds as f64 / 60.0) * data.forced_sub_detection_threshold as f64) as u64;
        println!("Calculated minimum file size for full subtitle: {} bytes", min_size);
        
        let mut valid_files = Vec::new();
        for (path, lang) in temp_files {
            if let Ok(metadata) = fs::metadata(&path) {
                if metadata.len() >= min_size {
                    valid_files.push((path, lang, metadata.len()));
                } else {
                    println!("Discarding forced/short subtitle: {:?} ({} bytes)", path.file_name().unwrap_or_default(), metadata.len());
                    fs::remove_file(&path).ok();
                }
            }
        }

        if valid_files.is_empty() {
            bail!("No full subtitles found after forced-sub filtering.");
        }

        // Source Prioritization
        let mut selected = None;
        for pref in &data.preferred_source_languages {
            if let Some(pos) = valid_files.iter().position(|(_, lang, _)| lang.eq_ignore_ascii_case(pref)) {
                selected = Some(valid_files.remove(pos));
                break;
            }
        }

        // Fallback: Largest file
        let selected = selected.unwrap_or_else(|| {
            let max_idx = valid_files
                .iter()
                .enumerate()
                .max_by_key(|(_, (_, _, size))| *size)
                .map(|(idx, _)| idx)
                .unwrap();
            valid_files.remove(max_idx)
        });

        // Cleanup unused remaining temp files
        for (path, _, _) in valid_files {
            fs::remove_file(path).ok();
        }

        // Rename winner to permanent source
        let final_source = dir.join(format!("{}.uaist.source", base_name));
        fs::rename(&selected.0, &final_source).context("Failed to preserve source file")?;

        // Update State
        state.used_source_file = Some(format!("{}.uaist.source", base_name));
        state.source_language_detected = Some(selected.1.clone());
        let state_json = serde_json::to_string_pretty(&state)?;
        fs::write(&state_path, state_json).ok();

        println!("Selected source: {} (Language: {})", final_source.file_name().unwrap_or_default().to_string_lossy(), selected.1);
        final_source
    };

    // Execute translation
    println!("Starting translation to {}...", target_lang_resolved);
    process_srt_file(
        &final_source_path,
        &target_lang_resolved,
        &data.target_language,
        api_config,
        api_key,
        args,
        Some(output_path)
    ).await?;

    // Update state upon successful completion
    state.completed_translations.push(data.target_language.clone());
    let state_json = serde_json::to_string_pretty(&state)?;
    fs::write(&state_path, state_json)?;

    Ok(())
}


// --- Core Translation Logic (Shared by Plugin & Standalone) ---

async fn process_srt_file(
    srt_path: &PathBuf,
    target_lang_resolved: &str,
    target_lang_code: &str,
    api_config: &ApiConfig,
    api_key: &str,
    args: &Args,
    force_output_path: Option<PathBuf>
) -> Result<()> {
    
    let srt_file = SrtFile::parse(srt_path).context(format!("Failed to parse {:?}", srt_path))?;
    println!("Loaded {:?} with {} blocks.", srt_path.file_name().unwrap_or_default(), srt_file.blocks.len());

    let glossprompt_path = srt_path.with_extension("glossprompt");
    let mut glossary_prompt = if glossprompt_path.exists() {
        println!("Found glossary prompt file.");
        fs::read_to_string(glossprompt_path).unwrap_or_default()
    } else {
        "".to_string()
    };

    if args.debug {
        fs::create_dir_all("./debug").ok();
    }

    // --- Glossary Generation Phase ---
    if args.make_glossary && glossary_prompt.is_empty() {
        if let Some(prompt_template) = &api_config.make_glossary_prompt {
            println!("Generating glossary...");
            let sys_prompt = prompt_template.replace("{TargetLanguage}", target_lang_resolved);
            
            // Gather text for context, adhering to limits if needed
            let mut context_text = String::new();
            for b in &srt_file.blocks {
                context_text.push_str(&b.text);
                context_text.push('\n');
            }

            if let Some(limit) = api_config.glossary_context_limit {
                if context_text.len() > limit {
                    println!("Warning: Source text exceeds context limit ({}). Truncating for glossary generation.", limit);
                    context_text.truncate(limit);
                }
            }

            match llm::call_llm(api_config, api_key, &sys_prompt, &context_text, args.debug, 999).await {
                Ok(response) => {
                    println!("Glossary generated successfully.");
                    glossary_prompt = format!("\n{}", response);
                },
                Err(e) => {
                    eprintln!("Failed to generate glossary: {}. Proceeding without it.", e);
                }
            }
        }
    }

    // --- Chunking & Resuming ---
    let cache_path = srt_path.with_extension("cache.json");
    let mut completed_translations: HashMap<usize, String> = if cache_path.exists() {
        let content = fs::read_to_string(&cache_path)?;
        serde_json::from_str(&content).unwrap_or_default()
    } else {
        HashMap::new()
    };

    let total_blocks = srt_file.blocks.len();
    let mut chunks = Vec::new();
    let mut current_chunk = Vec::new();

    for block in &srt_file.blocks {
        current_chunk.push(block.clone());
        if current_chunk.len() >= api_config.batch_size {
            chunks.push(current_chunk.clone());
            current_chunk.clear();
        }
    }
    if !current_chunk.is_empty() {
        chunks.push(current_chunk);
    }

    let pb = ProgressBar::new(total_blocks as u64);
    pb.set_style(ProgressStyle::default_bar()
        .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({eta})")
        .unwrap()
        .progress_chars("#>-"));

    let sys_prompt = api_config.translation_prompt
        .replace("{TargetLanguage}", target_lang_resolved)
        .replace("{GlossaryPrompt}", &glossary_prompt);

    // --- Translation Loop ---
    let mut processed_blocks = Vec::new();

    for (idx, chunk) in chunks.iter().enumerate() {
        let mut missing_blocks = Vec::new();
        for b in chunk {
            if !completed_translations.contains_key(&b.id) {
                missing_blocks.push(b.clone());
            }
        }

        if missing_blocks.is_empty() {
            // Chunk already completed, restore and continue
            for b in chunk {
                let mut trans_b = b.clone();
                trans_b.text = completed_translations.get(&b.id).unwrap().clone();
                processed_blocks.push(trans_b);
                pb.inc(1);
            }
            continue;
        }

        // Build context with overlap
        let start_idx = chunk.first().unwrap().id.saturating_sub(1);
        let overlap_start = start_idx.saturating_sub(api_config.window_overlap);
        
        let mut user_content = String::new();
        for i in overlap_start..start_idx {
            if let Some(b) = srt_file.blocks.get(i) {
                user_content.push_str(&format!("[[{}]] {}\n", b.id, b.text));
            }
        }
        
        user_content.push_str("--- TRANSLATE FROM HERE ---\n");
        for b in &missing_blocks {
            user_content.push_str(&format!("[[{}]] {}\n", b.id, b.text));
        }

        // Call API
        sleep(Duration::from_millis(api_config.rate_limit_delay)).await;
        match llm::call_llm(api_config, api_key, &sys_prompt, &user_content, args.debug, idx).await {
            Ok(response) => {
                let mut parsed_map = parse_response(&response);
                
                // Smart Partial-Batch Recovery
                let mut retry_needed = false;
                for b in &missing_blocks {
                    if let Some(trans_text) = parsed_map.remove(&b.id) {
                        completed_translations.insert(b.id, trans_text);
                    } else {
                        // Missing from response!
                        retry_needed = true;
                    }
                }

                if retry_needed {
                    // Save cache to not lose partial progress
                    fs::write(&cache_path, serde_json::to_string(&completed_translations)?).ok();
                    eprintln!("\nWarning: API omitted some lines in chunk {}. Retrying missing lines in next pass...", idx);
                    // We don't advance the main progress correctly if we break, 
                    // ideally we'd just loop this specific chunk, but for safety we bail and let user re-run
                    bail!("Partial failure in chunk {}. Cache saved. Please re-run to resume.", idx);
                }

                // Append to processed_blocks
                for b in chunk {
                    let mut trans_b = b.clone();
                    trans_b.text = completed_translations.get(&b.id).unwrap().clone();
                    processed_blocks.push(trans_b);
                    pb.inc(1);
                }

                // Save cache checkpoint
                fs::write(&cache_path, serde_json::to_string(&completed_translations)?).ok();

            },
            Err(e) => {
                bail!("Translation failed at chunk {}: {}", idx, e);
            }
        }
    }

    pb.finish_with_message("Translation completed.");

    // --- Save Phase ---
    let final_output_path = if let Some(p) = force_output_path {
        p // Plugin Mode provides an absolute target path
    } else {
        // Standalone naming convention logic
        let original_filename = srt_path.file_name().unwrap().to_string_lossy().to_string();
        let mut final_name = original_filename.clone();

        // 1. Try to extract detected source language from LLM block 99999999
        if let Some(detected_lang) = completed_translations.get(&99999999) {
            let possible_codes = crate::lang::get_possible_codes(detected_lang.trim());
            
            if let Some(idx) = original_filename.rfind('.') {
                let base_without_ext = &original_filename[..idx];
                let ext = &original_filename[idx..]; // e.g., ".srt"
                
                let mut replaced = false;
                for code in possible_codes {
                    let suffix = format!(".{}", code);
                    if base_without_ext.to_lowercase().ends_with(&suffix.to_lowercase()) {
                        // Match found! Replace the source lang code with the target lang code
                        let new_base = &base_without_ext[..base_without_ext.len() - suffix.len()];
                        final_name = format!("{}.{}{}", new_base, target_lang_code, ext);
                        replaced = true;
                        break;
                    }
                }
                
                // Fallback if no matching source code was found in the filename
                if !replaced {
                    final_name = format!("{}.{}{}", base_without_ext, target_lang_code, ext);
                }
            }
        } else {
            // No detected language block found, fallback to simple append
            if let Some(idx) = original_filename.rfind('.') {
                let (base, ext) = original_filename.split_at(idx);
                final_name = format!("{}.{}{}", base, target_lang_code, ext);
            } else {
                final_name = format!("{}.{}", original_filename, target_lang_code);
            }
        }
        
        srt_path.with_file_name(final_name)
    };

    let final_output_path = find_unique_filename(final_output_path);

    let final_srt = SrtFile { blocks: processed_blocks };
    final_srt.save(&final_output_path)?;
    std::fs::remove_file(cache_path).ok();
    
    println!("Saved to: {:?}", final_output_path.file_name().unwrap_or_default());

    Ok(())
}

fn find_unique_filename(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }

    let mut counter = 2;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_string();
    let parent = path.parent().unwrap();

    loop {
        let new_filename = if extension.is_empty() {
            format!("{}({})", stem, counter)
        } else {
            format!("{}({}).{}", stem, counter, extension)
        };
        
        let new_path = parent.join(new_filename);
        if !new_path.exists() {
            return new_path;
        }
        counter += 1;
    }
}