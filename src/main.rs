mod config;
mod llm;
mod srt;
mod lang;
mod probe;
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

#[derive(Deserialize, Debug, Clone)]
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

/// Outcome of handling one media file (plugin mode or standalone .mkv).
enum Outcome {
    Translated,
    AlreadyPresent,
    NoSource,
}

/// Everything `run_media_job` needs, whether it came from a plugin JSON payload
/// or was self-probed from a standalone media file.
struct MediaContext {
    media_path: PathBuf,
    ffmpeg_path: String,
    target_language: String,
    preferred_source_languages: Vec<String>,
    duration_seconds: u64,
    forced_sub_detection_threshold: u64,
    streams: Vec<StreamInfo>,
}

/// Spec 7.1: CLI Arguments
/// Universal AI Subtitle Translator
#[derive(Parser, Debug)]
#[command(author, version, about = "High-performance AI Subtitle Translator", long_about = None)]
struct Args {
    #[arg(short, long, help = "Input SRT/media file or glob pattern (Standalone mode)")]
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
        let json_content = fs::read_to_string(&plugin_json_path)
            .with_context(|| format!("Failed to read plugin json: {}", plugin_json_path))?;
        let data: PluginTranslateData = serde_json::from_str(&json_content)?;

        let target_lang = args.target.clone().unwrap_or(data.target_language.clone());
        let provider = args.provider.clone().unwrap_or(config.default_provider_nick.clone());

        let ctx = MediaContext {
            media_path: PathBuf::from(&data.media_path),
            ffmpeg_path: data.ffmpeg_path.clone(),
            target_language: target_lang,
            preferred_source_languages: data.preferred_source_languages.clone(),
            duration_seconds: data.duration_seconds,
            forced_sub_detection_threshold: data.forced_sub_detection_threshold,
            streams: data.streams,
        };

        match run_media_job(&ctx, &config, &provider, args.make_glossary, args.debug).await? {
            Outcome::Translated => println!("Plugin Translation completed successfully!"),
            Outcome::AlreadyPresent => println!("Translation already present/completed. Exiting 0."),
            // Plugin contract: a media with no usable source is an error (skip refresh).
            Outcome::NoSource => bail!("No suitable subtitle stream found to translate."),
        }
    } else if let Some(input_pattern) = args.input {
        // Spec 6.2: STANDALONE MODE (now supports media files too)
        let target_lang = args.target.clone().unwrap_or(config.default_target_language.clone());
        let provider = args.provider.clone().unwrap_or(config.default_provider_nick.clone());

        // A literal existing file bypasses globbing (so paths containing glob
        // metacharacters like '[' or '(' still work).
        let entries: Vec<PathBuf> = if Path::new(&input_pattern).is_file() {
            vec![PathBuf::from(&input_pattern)]
        } else {
            let options = MatchOptions {
                case_sensitive: false,
                require_literal_separator: false,
                require_literal_leading_dot: false,
            };
            glob_with(&input_pattern, options)
                .expect("Failed to read glob pattern")
                .filter_map(|e| e.ok())
                .collect()
        };

        let mut exit_code = 0;
        for path in entries {
            if is_media_file(&path) {
                // Self-probing media path: probe -> select source -> translate.
                println!("\nProcessing media: {:?}", path);
                match handle_media_standalone(&path, &target_lang, &config, &provider, args.make_glossary, args.debug).await {
                    // Exit codes let callers (uaiscan) classify the result:
                    //   0 = translated, 2 = already present, 3 = no source, 1 = error
                    Ok(Outcome::Translated) => println!("Done: {:?}", path),
                    Ok(Outcome::AlreadyPresent) => {
                        println!("Skip — target language already present: {:?}", path);
                        if exit_code == 0 {
                            exit_code = 2;
                        }
                    }
                    Ok(Outcome::NoSource) => {
                        println!("No translatable subtitle source found: {:?}", path);
                        if exit_code == 0 {
                            exit_code = 3;
                        }
                    }
                    Err(e) => {
                        println!("Error processing {:?}: {}", path, e);
                        exit_code = 1;
                    }
                }
            } else {
                // Existing behavior: translate an .srt directly with intelligent renaming.
                println!("\nTranslating: {:?}", path);
                match translator::translate_srt(
                    &path,
                    None, // Passing None triggers Intelligent Renaming
                    &target_lang,
                    &config,
                    &provider,
                    args.make_glossary,
                    args.debug,
                )
                .await
                {
                    Ok(detected) => {
                        if let Some(lang) = detected {
                            println!("Successfully detected source language: {}", lang);
                        }
                    }
                    Err(e) => {
                        println!("Error translating {:?}: {}", path, e);
                        exit_code = 1;
                    }
                }
            }
        }

        if exit_code != 0 {
            std::process::exit(exit_code);
        }
    } else {
        println!("Please provide -i <FILE> for Standalone mode or --pluginmode for Plugin mode.");
        println!("Use --help for more details.");
    }

    Ok(())
}

fn is_media_file(path: &Path) -> bool {
    const VIDEO: &[&str] = &[
        "mkv", "mp4", "avi", "m4v", "mov", "ts", "m2ts", "wmv", "mpg", "mpeg", "webm",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// Trailing language token of a subtitle filename (raw, e.g. "eng"/"hu"),
/// skipping modifier tokens like "forced"/"sdh".
fn sub_lang_token(sub_stem: &str, video_stem: &str) -> Option<String> {
    let remainder = if sub_stem.to_lowercase().starts_with(&video_stem.to_lowercase())
        && sub_stem.len() >= video_stem.len()
    {
        &sub_stem[video_stem.len()..]
    } else {
        sub_stem
    };
    let cleaned = remainder.replace(['_', ' ', '-'], ".");
    let modifiers = ["forced", "sdh", "cc", "hi", "full", "foreign", "default"];
    for tok in cleaned.split('.').filter(|t| !t.is_empty()).rev() {
        let t = tok.to_lowercase();
        if modifiers.contains(&t.as_str()) {
            continue;
        }
        return Some(t);
    }
    None
}

/// Standalone media handling: probe streams, detect an existing target-language
/// subtitle (skip if found), then run the shared selection+translation core.
async fn handle_media_standalone(
    media: &Path,
    target: &str,
    config: &AppConfig,
    provider: &str,
    make_glossary: bool,
    debug: bool,
) -> Result<Outcome> {
    let pr = probe::run(&config.ffprobe_path(), media)
        .with_context(|| format!("ffprobe failed for {:?}", media))?;

    let stem = media
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let dir = media.parent().unwrap_or_else(|| Path::new("."));

    // Codes that count as "the target language is already here".
    let target_codes: Vec<String> = lang::get_possible_codes(&lang::resolve_language(target))
        .into_iter()
        .map(|c| c.to_lowercase())
        .collect();

    let lang_is_target = |l: &str| target_codes.contains(&l.to_lowercase());

    // Already present as an internal track?
    if pr
        .subtitle_streams
        .iter()
        .any(|s| s.language.as_deref().map(lang_is_target).unwrap_or(false))
    {
        return Ok(Outcome::AlreadyPresent);
    }

    let mut streams: Vec<StreamInfo> = Vec::new();

    // Internal text subtitle tracks.
    for s in &pr.subtitle_streams {
        if probe::is_text_codec(s.codec.as_deref()) {
            streams.push(StreamInfo {
                index: s.index,
                language: s.language.clone(),
                codec: Some(probe::payload_codec(s.codec.as_deref())),
                is_external: false,
                path: None,
            });
        }
    }

    // External sibling .srt files belonging to this video.
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.to_lowercase());
            if ext.as_deref() != Some("srt") {
                continue;
            }
            let sstem = p
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if !sstem.to_lowercase().starts_with(&stem.to_lowercase()) {
                continue; // belongs to a different media file
            }
            let token = sub_lang_token(&sstem, &stem);
            if let Some(tok) = &token {
                if lang_is_target(tok) {
                    return Ok(Outcome::AlreadyPresent); // e.g. movie.hun.srt already exists
                }
            }
            streams.push(StreamInfo {
                index: -1,
                language: token,
                codec: Some("subrip".to_string()),
                is_external: true,
                path: Some(p.to_string_lossy().into_owned()),
            });
        }
    }

    if streams.is_empty() {
        return Ok(Outcome::NoSource);
    }

    let ctx = MediaContext {
        media_path: media.to_path_buf(),
        ffmpeg_path: config.ffmpeg_path(),
        target_language: target.to_string(),
        preferred_source_languages: config.preferred_source_languages.clone(),
        duration_seconds: pr.duration_seconds,
        forced_sub_detection_threshold: config.forced_threshold(),
        streams,
    };

    run_media_job(&ctx, config, provider, make_glossary, debug).await
}

/// Shared core (Spec 7.2): from a stream list, extract/select the best source
/// subtitle, translate it to the target language, and track state.
async fn run_media_job(
    ctx: &MediaContext,
    config: &AppConfig,
    provider: &str,
    make_glossary: bool,
    debug: bool,
) -> Result<Outcome> {
    let media_path = ctx.media_path.as_path();
    let media_dir = media_path.parent().unwrap_or_else(|| Path::new(""));
    let media_stem = media_path.file_stem().unwrap_or_default().to_string_lossy();
    let target_lang = ctx.target_language.clone();

    // Spec 6.1: Exact filename generation for plugin/media mode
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

    // Spec 7.2: State Verification (already translated -> AlreadyPresent)
    if state
        .completed_translations
        .iter()
        .any(|t| !t.is_empty() && t[0] == target_lang)
    {
        return Ok(Outcome::AlreadyPresent);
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

        for stream in &ctx.streams {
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
                let is_text = stream
                    .codec
                    .as_deref()
                    .map(|c| c == "subrip" || c == "ass" || c == "vtt")
                    .unwrap_or(false);
                if is_text {
                    let temp_path =
                        media_dir.join(format!("{}.temp_{}.srt", media_stem, stream.index));
                    println!("Extracting internal subtitle stream {} using FFmpeg...", stream.index);
                    let status = Command::new(&ctx.ffmpeg_path)
                        .args([
                            "-y",
                            "-i",
                            media_path.to_str().unwrap_or_default(),
                            "-map",
                            &format!("0:{}", stream.index),
                            temp_path.to_str().unwrap(),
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
            return Ok(Outcome::NoSource);
        }

        // Spec 7.2: Smart Filtering Pass 1 (Forced Sub Detection Threshold)
        let min_size = (ctx.duration_seconds / 60) * ctx.forced_sub_detection_threshold;
        let filtered_pass1: Vec<_> = candidates.iter().filter(|c| c.size >= min_size).cloned().collect();
        let current_candidates = if !filtered_pass1.is_empty() { filtered_pass1 } else { candidates.clone() };

        // Spec 7.2: Smart Filtering Pass 2 (< 20% of max size)
        let max_size = current_candidates.iter().map(|c| c.size).max().unwrap_or(0);
        let min_size_pass2 = (max_size as f64 * 0.2) as u64;
        let final_candidates: Vec<_> = current_candidates.into_iter().filter(|c| c.size >= min_size_pass2).collect();

        if final_candidates.is_empty() {
            return Ok(Outcome::NoSource);
        }

        // Spec 7.2: Source Prioritization
        let mut selected_idx = 0;
        let mut found_pref = false;
        for pref in &ctx.preferred_source_languages {
            if let Some(idx) = final_candidates.iter().position(|c| c.language.as_deref() == Some(pref)) {
                selected_idx = idx;
                found_pref = true;
                break;
            }
        }

        if !found_pref {
            // Fallback to largest file
            selected_idx = final_candidates
                .iter()
                .enumerate()
                .max_by_key(|(_, c)| c.size)
                .map(|(i, _)| i)
                .unwrap_or(0);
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
            Some(output_srt_path.clone()), // Some() forces Plugin/Media Mode naming
            &target_lang,
            config,
            provider,
            make_glossary,
            debug,
        )
        .await?;

        if let Some(lang) = detected_lang {
            state.detected_source_language = Some(lang);
        }

        let output_str = output_srt_path.to_string_lossy().into_owned();
        if !state
            .completed_translations
            .iter()
            .any(|t| !t.is_empty() && t[0] == target_lang)
        {
            state.completed_translations.push(vec![target_lang.clone(), output_str]);
        }
        fs::write(&state_path, serde_json::to_string_pretty(&state)?)?;

        Ok(Outcome::Translated)
    } else {
        Ok(Outcome::NoSource)
    }
}
