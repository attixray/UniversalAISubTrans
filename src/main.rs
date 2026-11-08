mod align;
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

/// How a subtitle's language was determined (reliability differs: metadata and
/// filename are *claims* that a bad rip can get wrong; llm is content-verified).
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum DetectionMethod {
    Metadata, // ffprobe stream language tag (internal track)
    Filename, // language token in the subtitle filename (external sibling)
    Llm,      // content detection by the translation model
    Unknown,  // no language information available
}

/// Outcome of handling one media file (plugin mode or standalone .mkv).
#[derive(Clone, Copy)]
enum Outcome {
    Translated,
    AlreadyPresent,
    NoSource,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Translated => "translated",
            Outcome::AlreadyPresent => "already_present",
            Outcome::NoSource => "no_source",
        }
    }
}

/// Structured report of one media job — drives human output, exit codes and --json.
struct JobReport {
    outcome: Outcome,
    media: String,
    target: String,
    output: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    source_language: Option<String>, // verified by the LLM
    source_language_method: Option<DetectionMethod>,
    claimed_source_language: Option<String>,
    claimed_source_method: Option<DetectionMethod>,
}

impl JobReport {
    /// A report with only the outcome filled in (already-present / no-source).
    fn simple(outcome: Outcome, media: &Path, target: &str) -> Self {
        JobReport {
            outcome,
            media: media.display().to_string(),
            target: target.to_string(),
            output: None,
            provider: None,
            model: None,
            source_language: None,
            source_language_method: None,
            claimed_source_language: None,
            claimed_source_method: None,
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "result": self.outcome.as_str(),
            "media": self.media,
            "target": self.target,
            "output": self.output,
            "provider": self.provider,
            "model": self.model,
            "source_language": self.source_language,
            "source_language_method": self.source_language_method,
            "claimed_source_language": self.claimed_source_language,
            "claimed_source_method": self.claimed_source_method,
        })
    }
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

    #[arg(long, alias = "force", help = "Re-translate even if a target subtitle already exists (overwrites it)")]
    retranslate: bool,

    #[arg(long, help = "Emit a machine-readable JSON result line (for uaiscan)")]
    json: bool,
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

        migrate_legacy_sidecars(&ctx.media_path);
        let report = run_media_job(&ctx, &config, &provider, args.make_glossary, args.retranslate, args.debug).await?;
        if args.json {
            emit_json(report.to_json());
        }
        match report.outcome {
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
            let matched: Vec<PathBuf> = glob_with(&input_pattern, options)
                .expect("Failed to read glob pattern")
                .filter_map(|e| e.ok())
                .collect();
            glob_work_items(matched)
        };

        let mut exit_code = 0;
        for path in entries {
            if is_media_file(&path) {
                // Self-probing media path: probe -> select source -> translate.
                println!("\nProcessing media: {:?}", path);
                match handle_media_standalone(&path, &target_lang, &config, &provider, args.make_glossary, args.retranslate, args.debug).await {
                    // Exit codes let callers (uaiscan) classify the result:
                    //   0 = translated, 2 = already present, 3 = no source, 1 = error
                    Ok(report) => {
                        if args.json {
                            emit_json(report.to_json());
                        }
                        match report.outcome {
                            Outcome::Translated => println!("Done: {:?}", path),
                            Outcome::AlreadyPresent => {
                                println!("Skip — target language already present: {:?}", path);
                                if exit_code == 0 {
                                    exit_code = 2;
                                }
                            }
                            Outcome::NoSource => {
                                println!("No translatable subtitle source found: {:?}", path);
                                if exit_code == 0 {
                                    exit_code = 3;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        println!("Error processing {:?}: {}", path, e);
                        if args.json {
                            emit_json(serde_json::json!({
                                "result": "error",
                                "media": path.display().to_string(),
                                "target": target_lang,
                                "error": e.to_string(),
                            }));
                        }
                        exit_code = 1;
                    }
                }
            } else {
                // Existing behavior: translate an .srt directly with intelligent renaming.
				println!("\nTranslating (to {}): {:?}", target_lang, path);
                match translator::translate_srt(
                    &path,
                    None, // Passing None triggers Intelligent Renaming
                    &target_lang,
                    &config,
                    &provider,
                    args.make_glossary,
                    false, // explicit .srt request: translate regardless of source language
                    args.debug,
                )
                .await
                {
                    Ok(translator::TranslationOutcome::Completed(info)) => {
                        if let Some(lang) = &info.detected_source {
                            println!("Successfully detected source language: {}", lang);
                        }
                        if args.json {
                            emit_json(serde_json::json!({
                                "result": "translated",
                                "input": path.display().to_string(),
                                "target": target_lang,
                                "provider": info.provider_nick,
                                "model": info.model,
                                "source_language": info.detected_source,
                            }));
                        }
                    }
                    // Not reachable with the skip flag off, but handle for completeness.
                    Ok(translator::TranslationOutcome::SourceIsTarget) => {
                        println!("Source already in target language: {:?}", path);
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

/// Print a machine-readable result line for uaiscan to parse. The sentinel prefix
/// lets the scanner pick it out of uaist's normal stdout.
fn emit_json(value: serde_json::Value) {
    println!("@@UAIST_JSON@@ {}", value);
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

/// True if the path has an .srt extension (any case).
fn is_srt(path: &Path) -> bool {
    path.extension().is_some_and(|x| x.eq_ignore_ascii_case("srt"))
}

/// The glob matches worth processing. A pattern like "the.*" also matches the
/// files next to the videos it matches: their .srt sidecars belong to those media
/// jobs (as sources or finished targets), and anything else (.nfo, .jpg, working
/// or old uaist files) isn't a subtitle at all.
fn glob_work_items(matched: Vec<PathBuf>) -> Vec<PathBuf> {
    let media: Vec<(PathBuf, String)> = matched
        .iter()
        .filter(|p| is_media_file(p))
        .map(|p| {
            let dir = p.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
            (dir, p.file_stem().unwrap_or_default().to_string_lossy().into_owned())
        })
        .collect();
    matched
        .into_iter()
        .filter(|p| {
            if is_media_file(p) {
                return true;
            }
            let dir = p.parent().unwrap_or_else(|| Path::new(""));
            is_srt(p) && !media.iter().any(|(d, stem)| d == dir && is_sidecar_of(p, stem))
        })
        .collect()
}

/// Trailing language token of a subtitle filename (raw, e.g. "eng"/"hu"),
/// skipping modifier tokens like "forced"/"sdh".
fn sub_lang_token(sub_stem: &str, video_stem: &str) -> Option<String> {
    // Strip the leading video-stem prefix when present. `str::get` is used instead
    // of direct slicing so a non-ASCII byte offset can never panic; on a non-char
    // boundary it falls back to the whole stem (the rev-scan below still finds the
    // trailing language token correctly).
    let remainder = if sub_stem.to_lowercase().starts_with(&video_stem.to_lowercase()) {
        sub_stem.get(video_stem.len()..).unwrap_or(sub_stem)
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
#[allow(clippy::too_many_arguments)] // cohesive media-handling params
async fn handle_media_standalone(
    media: &Path,
    target: &str,
    config: &AppConfig,
    provider: &str,
    make_glossary: bool,
    retranslate: bool,
    debug: bool,
) -> Result<JobReport> {
    migrate_legacy_sidecars(media);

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

    // Already present as a *text* internal track? (Image subs like PGS/VOBSUB
    // can't be turned into an .srt, so they don't count as "already present".)
    // --retranslate ignores existing target subtitles so they can be replaced.
    if !retranslate
        && pr.subtitle_streams.iter().any(|s| {
            probe::is_text_codec(s.codec.as_deref())
                && s.language.as_deref().map(lang_is_target).unwrap_or(false)
        })
    {
        return Ok(JobReport::simple(Outcome::AlreadyPresent, media, target));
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
            if !is_sidecar_of(&p, &stem) {
                continue; // not an .srt, or belongs to a different media file
            }
            let sstem = p
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let token = sub_lang_token(&sstem, &stem);
            if let Some(tok) = &token {
                if lang_is_target(tok) {
                    if retranslate {
                        // Existing target sub is what we're replacing — never feed
                        // it back as a translation source.
                        continue;
                    }
                    return Ok(JobReport::simple(Outcome::AlreadyPresent, media, target)); // e.g. movie.hun.srt already exists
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
        return Ok(JobReport::simple(Outcome::NoSource, media, target));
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

    run_media_job(&ctx, config, provider, make_glossary, retranslate, debug).await
}

/// Shared core (Spec 7.2): from a stream list, extract/select the best source
/// subtitle and translate it to the target language. No state file is kept: the
/// subtitle sidecars next to the media are the record (see `settle_source`).
#[allow(clippy::too_many_arguments)] // cohesive media-handling params
async fn run_media_job(
    ctx: &MediaContext,
    config: &AppConfig,
    provider: &str,
    make_glossary: bool,
    retranslate: bool,
    debug: bool,
) -> Result<JobReport> {
    let media_path = ctx.media_path.as_path();
    let media_dir = media_path.parent().unwrap_or_else(|| Path::new(""));
    let media_stem = media_path.file_stem().unwrap_or_default().to_string_lossy();
    let target_lang = ctx.target_language.clone();

    // Spec 6.1: Exact filename generation for plugin/media mode
    let output_srt_name = format!("{}.{}.srt", media_stem, target_lang);
    let output_srt_path = media_dir.join(&output_srt_name);

    // Spec 7.2: Already translated -> AlreadyPresent (the output itself is the
    // record). --retranslate bypasses this so the output can be regenerated.
    if !retranslate && output_srt_path.exists() {
        return Ok(JobReport::simple(Outcome::AlreadyPresent, media_path, &target_lang));
    }

    // Spec 7.2: Extraction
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
                // Never feed our own previous output back as the source (--retranslate).
                if same_file(&path, &output_srt_path) {
                    continue;
                }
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
                        "-hide_banner",
                        "-loglevel", "error",
                        "-nostdin",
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
        return Ok(JobReport::simple(Outcome::NoSource, media_path, &target_lang));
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
        return Ok(JobReport::simple(Outcome::NoSource, media_path, &target_lang));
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

    // Record what the source language was *claimed* to be and how: an internal
    // track's label came from ffprobe metadata, an external sibling's from its
    // filename. (The LLM later verifies the actual language.)
    let claimed_lang = selected.language.clone();
    let claimed_method = Some(match (&selected.language, selected.is_temp) {
        (None, _) => DetectionMethod::Unknown,
        (Some(_), true) => DetectionMethod::Metadata, // internal track tag
        (Some(_), false) => DetectionMethod::Filename, // external sibling filename
    });

    // Cleanup unused temp files
    for c in &candidates {
        if c.is_temp && c.path != selected.path && c.path.exists() {
            let _ = fs::remove_file(&c.path);
        }
    }

    // Spec 7.2: Source Preservation. An extracted track is translated from a
    // working copy whose name isn't *.srt, so an interrupted run never leaves a
    // stray .srt for the sibling scan; the copy + cache let a re-run resume. An
    // external sidecar is translated in place.
    let working_source = if selected.is_temp {
        let work = media_dir.join(format!("{}.uaist.source", media_stem));
        fs::rename(&selected.path, &work)?;
        Some(work)
    } else {
        None
    };
    let input_path = working_source.clone().unwrap_or_else(|| selected.path.clone());

    // Spec 7.2: Execute Translation
    println!("Translating (to {}): {:?}", target_lang, input_path);
    let outcome = translator::translate_srt(
        &input_path,
        Some(output_srt_path.clone()), // Some() forces Plugin/Media Mode naming
        &target_lang,
        config,
        provider,
        make_glossary,
        true, // media/plugin: if the source is already the target language, skip it
        debug,
    )
    .await?;

    let info = match outcome {
        translator::TranslationOutcome::SourceIsTarget => {
            // The selected source is already in the target language, so nothing was
            // translated. An extracted track becomes the target subtitle itself, so
            // repeat runs skip without another API call.
            if let Some(work) = &working_source {
                settle_source(work, Some(output_srt_path.as_path()), media_dir, &media_stem);
            }
            return Ok(JobReport::simple(Outcome::AlreadyPresent, media_path, &target_lang));
        }
        translator::TranslationOutcome::Completed(info) => info,
    };

    // Keep the extracted source as a regular subtitle named by its language
    // (model-verified, else the track's tag), e.g. movie.eng.srt.
    if let Some(work) = &working_source {
        let dest = source_sidecar_path(media_dir, &media_stem, info.detected_source.as_deref(), claimed_lang.as_deref());
        settle_source(work, dest.as_deref(), media_dir, &media_stem);
    }

    Ok(JobReport {
        outcome: Outcome::Translated,
        media: media_path.display().to_string(),
        target: target_lang,
        output: Some(output_srt_path.to_string_lossy().into_owned()),
        provider: info.provider_nick,
        model: info.model,
        source_language: info.detected_source,
        source_language_method: Some(DetectionMethod::Llm),
        claimed_source_language: claimed_lang,
        claimed_source_method: claimed_method,
    })
}

/// True if `path` is an `.srt` sidecar of the media file with this stem.
fn is_sidecar_of(path: &Path, media_stem: &str) -> bool {
    is_srt(path)
        && path.is_file()
        && path
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with(&media_stem.to_lowercase()))
}

/// True if both paths exist and name the same file (however they are spelled).
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Where an extracted source subtitle is kept: `<stem>.<lang>.srt`, named by the
/// model-verified language, else the claimed one. None if neither is recognized.
fn source_sidecar_path(dir: &Path, stem: &str, verified: Option<&str>, claimed: Option<&str>) -> Option<PathBuf> {
    let code = verified
        .and_then(lang::sidecar_code)
        .or_else(|| claimed.and_then(lang::sidecar_code))?;
    Some(dir.join(format!("{}.{}.srt", stem, code)))
}

/// Move a working source subtitle to `dest` so it stays useful as a regular
/// sidecar. It is deleted instead when there is no `dest`, `dest` is taken, or an
/// identical sidecar of this media already exists (e.g. it was copied from one).
fn settle_source(work: &Path, dest: Option<&Path>, dir: &Path, stem: &str) {
    if let Some(dest) = dest {
        if !dest.exists() && !has_identical_sidecar(work, dir, stem) && fs::rename(work, dest).is_ok() {
            println!("Kept source subtitle: {:?}", dest);
            return;
        }
    }
    let _ = fs::remove_file(work);
}

/// True if some `.srt` sidecar of the media in `dir` has the same bytes as `file`.
fn has_identical_sidecar(file: &Path, dir: &Path, stem: &str) -> bool {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let (Ok(bytes), Ok(rd)) = (fs::read(file), fs::read_dir(dir)) else {
        return false;
    };
    rd.flatten().map(|e| e.path()).any(|p| {
        is_sidecar_of(&p, stem)
            && fs::metadata(&p).is_ok_and(|m| m.len() == bytes.len() as u64)
            && fs::read(&p).is_ok_and(|b| b == bytes)
    })
}

/// Convert what older versions left next to a media file (`<stem>.uaist.state` +
/// `<stem>.uaist.source`): the preserved source becomes a regular
/// `<stem>.<lang>.srt` (or is dropped, see `settle_source`) and the state file
/// is deleted.
fn migrate_legacy_sidecars(media: &Path) {
    let dir = media.parent().unwrap_or_else(|| Path::new(""));
    let stem = media.file_stem().unwrap_or_default().to_string_lossy();
    let state_path = dir.join(format!("{}.uaist.state", stem));
    let Ok(text) = fs::read_to_string(&state_path) else {
        return;
    };
    let state: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let source = dir.join(format!("{}.uaist.source", stem));
    if source.is_file() {
        let verified = state["detected_source_language"].as_str();
        let claimed = state["subtitles"][0]["claimed_source_language"].as_str();
        let dest = source_sidecar_path(dir, &stem, verified, claimed);
        settle_source(&source, dest.as_deref(), dir, &stem);
    }
    if fs::remove_file(&state_path).is_ok() {
        println!("Removed old state file: {:?}", state_path);
    }
}
