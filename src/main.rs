mod config;
mod llm;
mod srt;
mod lang;
mod translator;
#[cfg(test)]
mod tests; // Added tests module

use anyhow::{Context, Result, bail};
use clap::Parser;
use std::path::{PathBuf, Path};
use std::fs;
use serde::{Deserialize, Serialize};
use std::process::Command;
use glob::{glob_with, MatchOptions};

use crate::config::AppConfig;

// Spec 7.2: Plugin Mode Integration Data Structures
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
    codec: Option<String>, 
    is_external: bool,
    path: Option<String>,
}

// Spec 3.1: Media Directory Files (Plugin Mode state tracking)
#[derive(Serialize, Deserialize, Default, Debug)]
struct UaistState {
    used_source_file: Option<String>,
    detected_source_language: Option<String>,
    completed_translations: Vec<Vec<String>>,
}

/// Spec 7.1: CLI Arguments
/// Universal AI Subtitle Translator
#[derive(Parser, Debug)]
#[command(author, version, about = "High-performance AI Subtitle Translator", long_about = None)]
struct Args {
    #[arg(short, long, help = "Input SRT file or glob pattern (Standalone mode)")]
    input: Option<String>,

    #[arg(short, long, help = "Target language (e.g. 'hun' or 'Hungarian')")]
    target: Option<String>,

    #[arg(short, long, help = "Provider nickname from config")]
    provider: Option<String>,

    #[arg(long, help = "Path to plugin data JSON (Plugin mode)")]
    pluginmode: Option<String>,

    #[arg(long, help = "Enable debug output")]
    debug: bool,
    
    #[arg(long, help = "Create and use glossary")]
    make_glossary: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Spec 5.1: Progressive Initialization
    let mut config = AppConfig::load()?;
    if let Err(e) = config.merge_api_keys() {
        println!("Note: {}", e);
    }

    let args = Args::parse();

    if let Some(plugin_json_path) = args.pluginmode {
        // Spec 7.2: PLUGIN MODE Execution
        
        // 1. Parse Payload
        let json_content = fs::read_to_string(&plugin_json_path)
            .with_context(|| format!("Failed to read plugin json: {}", plugin_json_path))?;
        let data: PluginTranslateData = serde_json::from_str(&json_content)?;

        let target_lang = args.target.unwrap_or(data.target_language.clone());
        let provider = args.provider.unwrap_or(config.default_provider_nick.clone());

        let media_path = Path::new(&data.media_path);
        let media_dir = media_path.parent().unwrap_or(Path::new(""));
        let media_stem = media_path.file_stem().unwrap_or_default().to_string_lossy();
        
        // Spec 6.1: Exact filename generation for plugin mode
        let output_srt_name = format!("{}.{}.srt", media_stem, target_lang);
        let output_srt_path = media_dir.join(&output_srt_name);

        // Spec 7.2: State file management
        let state_file_name = format!("{}.uaist.state", media_stem);
        let state_path = media_dir.join(&state_file_name);
        let mut state: UaistState = if state_path.exists() {
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap_or_default()).unwrap_or_default()
        } else {
            UaistState::default()
        };

        // Spec 7.2: State Verification (Exit 0 if already translated)
        if state.completed_translations.iter().any(|t| t.len() >= 1 && t[0] == target_lang) {
            println!("Translation for target language '{}' already completed. Exiting 0.", target_lang);
            std::process::exit(0);
        }

        let mut input_srt_path: Option<PathBuf> = None;

        if let Some(ref source_file) = state.used_source_file {
            let p = PathBuf::from(source_file);
            if p.exists() {
                println!("Using previously preserved source file: {:?}", p);
                input_srt_path = Some(p);
            }
        }

        if input_srt_path.is_none() {
            // Spec 7.2: Extraction (if necessary)
            #[derive(Debug, Clone)]
            struct SubCandidate {
                path: PathBuf,
                size: u64,
                language: Option<String>,
                is_temp: bool,
            }
            let mut candidates = Vec::new();

            for stream in &data.streams {
                if stream.is_external {
                    if let Some(ref path_str) = stream.path {
                        let path = PathBuf::from(path_str);
                        if let Ok(meta) = fs::metadata(&path) {
                            candidates.push(SubCandidate {
                                path,
                                size: meta.len(),
                                language: stream.language.clone(),
                                is_temp: false,
                            });
                        }
                    }
                } else if stream.index >= 0 {
                    let is_text = stream.codec.as_deref().map(|c| c == "subrip" || c == "ass" || c == "vtt").unwrap_or(false);
                    if is_text {
                        let temp_path = media_dir.join(format!("{}.temp_{}.srt", media_stem, stream.index));
                        println!("Extracting internal subtitle stream {} using FFmpeg...", stream.index);
                        let status = Command::new(&data.ffmpeg_path)
                            .args(&[
                                "-y", 
                                "-i", &data.media_path,
                                "-map", &format!("0:{}", stream.index),
                                temp_path.to_str().unwrap()
                            ])
                            .status();

                        if let Ok(st) = status {
                            if st.success() {
                                if let Ok(meta) = fs::metadata(&temp_path) {
                                    candidates.push(SubCandidate {
                                        path: temp_path,
                                        size: meta.len(),
                                        language: stream.language.clone(),
                                        is_temp: true,
                                    });
                                }
                            }
                        }
                    }
                }
            }

            if candidates.is_empty() {
                bail!("No suitable subtitle streams found or extracted.");
            }

            // Spec 7.2: Smart Filtering Pass 1 (Forced Sub Detection Threshold)
            let min_size = (data.duration_seconds / 60) * data.forced_sub_detection_threshold;
            let filtered_pass1: Vec<_> = candidates.iter().filter(|c| c.size >= min_size).cloned().collect();
            let current_candidates = if !filtered_pass1.is_empty() { filtered_pass1 } else { candidates.clone() };

            // Spec 7.2: Smart Filtering Pass 2 (< 20% of max size)
            let max_size = current_candidates.iter().map(|c| c.size).max().unwrap_or(0);
            let min_size_pass2 = (max_size as f64 * 0.2) as u64;
            let final_candidates: Vec<_> = current_candidates.into_iter().filter(|c| c.size >= min_size_pass2).collect();

            if final_candidates.is_empty() {
                bail!("No valid subtitle tracks remained after filtering.");
            }

            // Spec 7.2: Source Prioritization
            let mut selected_idx = 0;
            let mut found_pref = false;
            for pref in &data.preferred_source_languages {
                if let Some(idx) = final_candidates.iter().position(|c| c.language.as_deref() == Some(pref)) {
                    selected_idx = idx;
                    found_pref = true;
                    break;
                }
            }

            if !found_pref {
                // Fallback to largest file
                selected_idx = final_candidates.iter().enumerate().max_by_key(|(_, c)| c.size).map(|(i, _)| i).unwrap_or(0);
            }

            let selected = final_candidates[selected_idx].clone();

            // Spec 7.2: Source Preservation
            let source_preservation_path = media_dir.join(format!("{}.uaist.source", media_stem));
            if selected.is_temp {
                fs::rename(&selected.path, &source_preservation_path)?;
            } else {
                fs::copy(&selected.path, &source_preservation_path)?;
            }

            input_srt_path = Some(source_preservation_path.clone());
            state.used_source_file = Some(source_preservation_path.to_string_lossy().into_owned());

            // Cleanup unused temp files
            for c in candidates {
                if c.is_temp && c.path != selected.path && c.path.exists() {
                    let _ = fs::remove_file(c.path);
                }
            }
        }

        // Spec 7.2: Execute Translation & Update State
        if let Some(input_path) = input_srt_path {
            println!("Translating: {:?}", input_path);
            let detected_lang = translator::translate_srt(
                &input_path, 
                Some(output_srt_path.clone()), // Passing Some() forces Plugin Mode naming 
                &target_lang, 
                &config, 
                &provider, 
                args.make_glossary,
                args.debug
            ).await?;

            // Update and save state
            if let Some(lang) = detected_lang {
                state.detected_source_language = Some(lang);
            }
            
            let output_str = output_srt_path.to_string_lossy().into_owned();
            if !state.completed_translations.iter().any(|t| t.len() >= 1 && t[0] == target_lang) {
                state.completed_translations.push(vec![target_lang.clone(), output_str]);
            }
            fs::write(&state_path, serde_json::to_string_pretty(&state)?)?;
            
            println!("Plugin Translation completed successfully!");
        } else {
            bail!("No suitable subtitle stream found to translate.");
        }

    } else if let Some(input_pattern) = args.input {
        // Spec 6.2: STANDALONE MODE
        let target_lang = args.target.unwrap_or(config.default_target_language.clone());
        let provider = args.provider.unwrap_or(config.default_provider_nick.clone());

        let options = MatchOptions {
            case_sensitive: false,
            require_literal_separator: false,
            require_literal_leading_dot: false,
        };

        for entry in glob_with(&input_pattern, options).expect("Failed to read glob pattern") {
            match entry {
                Ok(path) => {
                    println!("\nTranslating: {:?}", path);
                    match translator::translate_srt(
                        &path, 
                        None, // Passing None triggers Intelligent Renaming
                        &target_lang, 
                        &config, 
                        &provider, 
                        args.make_glossary,
                        args.debug
                    ).await {
                        Ok(detected) => {
                            if let Some(lang) = detected {
                                println!("Successfully detected source language: {}", lang);
                            }
                        }
                        Err(e) => println!("Error translating {:?}: {}", path, e),
                    }
                },
                Err(e) => println!("Glob pattern matching error: {:?}", e),
            }
        }
    } else {
        println!("Please provide either --input for Standalone mode or --pluginmode for Plugin mode.");
        println!("Use --help for more details.");
    }

    Ok(())
}