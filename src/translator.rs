use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use std::collections::{HashMap, HashSet};
use std::path::{PathBuf, Path};
use std::time::Duration;
use tokio::time::sleep;
use reqwest::Client;
use std::fs;

use crate::config::{AppConfig, ApiConfig};
use crate::srt::{SrtFile, SrtEncoding, SubtitleBlock, parse_response, to_wire, from_wire};
use crate::align::{self, Misalignment};
use crate::lang;
use crate::llm;

/// Appended to every provider's TranslationPrompt, so the cue-format contract
/// holds even with older settings files whose prompt invited multi-line output.
const FORMAT_RULES: &str = "\
Each [[ID]] line is exactly one subtitle. A line break inside a subtitle is written as <br>.
Return exactly one [[ID]] line for every ID under the subtitles to translate, in the same order.
Never split one subtitle into several IDs and never merge several subtitles into one ID, even if a sentence continues in the next subtitle.
Keep every <br> where it belongs in the translation, and keep formatting tags such as <i>...</i> as they are.";

/// Re-check a complete batch against its source for a cue shift. Context cues
/// (already accepted) are included so a shift right at the batch start is
/// visible too. Returns the problem and the affected cue ID range.
fn check_batch(
    srt_file: &SrtFile,
    processed_map: &HashMap<usize, String>,
    context_start: usize,
    current_idx: usize,
    end_idx: usize,
) -> Option<(Misalignment, usize, usize)> {
    let mut src: Vec<&str> = Vec::new();
    let mut trn: Vec<&str> = Vec::new();
    let mut first = context_start;
    for i in context_start..end_idx {
        let block = &srt_file.blocks[i];
        match processed_map.get(&block.id) {
            Some(t) => {
                src.push(&block.text);
                trn.push(t);
            }
            // A context cue without a translation (e.g. a resumed run): start
            // the check after it instead of comparing against a gap.
            None if i < current_idx => {
                src.clear();
                trn.clear();
                first = i + 1;
            }
            None => return None,
        }
    }
    let m = align::find_misalignment(&src, &trn, current_idx - first)?;
    let a = srt_file.blocks[first + m.start].id;
    let b = srt_file.blocks[first + m.end - 1].id;
    Some((m, a, b))
}

/// Look up a provider's config entry by nickname (no key required).
fn find_provider_cfg<'a>(config: &'a AppConfig, nick: &str) -> Result<&'a ApiConfig> {
    config.api_configs.iter()
        .find(|c| c.nicks.iter().any(|n| n == nick))
        .with_context(|| format!("Provider nick '{}' not found in configuration.", nick))
}

/// Resolve a provider nickname to its config + API key.
fn resolve_provider<'a>(config: &'a AppConfig, nick: &str) -> Result<(&'a ApiConfig, &'a String)> {
    let cfg = find_provider_cfg(config, nick)?;
    let key = config.api_keys.get(nick)
        .with_context(|| format!("API key missing for provider '{}'. Add it to uaist_api_keys.toml.", nick))?;
    Ok((cfg, key))
}

/// Details of a finished translation: what was detected and what produced it.
pub struct CompletionInfo {
    /// Source language as detected by the model (the `[[99999999]]` line).
    pub detected_source: Option<String>,
    /// Provider nick that actually produced the (final) output.
    pub provider_nick: Option<String>,
    /// Model id of that provider.
    pub model: Option<String>,
}

/// Outcome of a translation run.
pub enum TranslationOutcome {
    /// Completed and written to disk.
    Completed(CompletionInfo),
    /// The source was already in the target language; nothing was written.
    SourceIsTarget,
}

/// True if the LLM-detected source language is effectively the same as the target
/// (handles name<->code variants, e.g. "Hungarian" vs "hun" vs "hu").
fn language_matches_target(detected: &str, target: &str) -> bool {
    let codes = |s: &str| -> HashSet<String> {
        let mut set: HashSet<String> = lang::get_possible_codes(s)
            .into_iter()
            .map(|c| c.to_lowercase())
            .collect();
        // Resolve names<->codes both ways (e.g. "hun" -> "Hungarian" -> hun/hu).
        for c in lang::get_possible_codes(&lang::resolve_language(s)) {
            set.insert(c.to_lowercase());
        }
        set.insert(s.trim().to_lowercase());
        set
    };
    let detected_codes = codes(detected);
    codes(target).iter().any(|t| detected_codes.contains(t))
}

/// Spec Section 5: Core Translation Logic
/// Core translation loop featuring the Sliding Window mechanism and Resume Cache.
/// When `skip_if_source_is_target` is set, the run aborts (without writing output)
/// as soon as the model reports a source language equal to the target.
#[allow(clippy::too_many_arguments)] // cohesive translation params; a struct adds more noise than it removes
pub async fn translate_srt(
    input_path: &Path,
    output_path_override: Option<PathBuf>,
    target_lang: &str,
    config: &AppConfig,
    provider_nick: &str,
    _make_glossary: bool, // Passed from CLI, can be expanded later
    skip_if_source_is_target: bool,
    debug: bool
) -> Result<TranslationOutcome> {

    // Ordered list of provider nicks to try: the requested/default one first,
    // then its configured fallbacks. The requested provider's config must exist,
    // but it need not have a key — a preferred-but-keyless provider (e.g. one you
    // intend to add later) is skipped gracefully so the run still proceeds.
    let requested_cfg = find_provider_cfg(config, provider_nick)?;
    let mut order: Vec<String> = vec![provider_nick.to_string()];
    if let Some(fallbacks) = &requested_cfg.fallbacks {
        order.extend(fallbacks.iter().cloned());
    }

    // Resolve each to (config, key); keep only those that have a key. The first
    // survivor becomes the effective primary.
    let mut chain: Vec<(String, &ApiConfig, &String)> = Vec::new();
    let mut display_names: Vec<String> = Vec::new(); // Új lista a kiíráshoz
    let mut seen: HashSet<String> = HashSet::new();
    
    for nick in &order {
        if !seen.insert(nick.clone()) {
            continue;
        }
        match resolve_provider(config, nick) {
            Ok((cfg, key)) => {
                chain.push((nick.clone(), cfg, key));
                display_names.push(nick.clone()); // Sikeres betöltés: normál név
            },
            Err(e) => {
                display_names.push(format!("({})", nick)); // Nincs kulcs: zárójeles név
                if debug {
                    println!("Note: skipping provider '{}': {}", nick, e);
                }
            }
        }
    }

    if chain.is_empty() {
        bail!(
            "No usable provider: none of [{}] has an API key in uaist_api_keys.toml.",
            order.join(", ")
        );
    }

    // A display_names listát használjuk a kiíráshoz
    if display_names.len() > 1 || chain[0].0 != provider_nick {
        println!("Provider chain: {}", display_names.join(" -> "));
    }

    // Windowing parameters come from the effective primary (chain[0]) so the
    // sliding window stays consistent for the whole file even if we fall back.
    let batch_size = chain[0].1.batch_size;
    let overlap = chain[0].1.window_overlap;
    let sticky = chain[0].1.sticky_fallback.unwrap_or(true);

    // Shared HTTP client (connection pooling + a sane per-request timeout).
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .context("Failed to build HTTP client")?;

    let srt_file = SrtFile::parse(input_path)?;
    let source_encoding = srt_file.encoding;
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

    // Spec 4.1: The Sliding Window Context (batch_size / overlap resolved above)
    let mut current_idx = 0;
    // Sticky fallback: index into `chain` of the provider that last succeeded.
    let mut active = 0usize;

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

        // Spec 5.3: Build Context Prompt (Sliding Window).
        // Note: timestamps are intentionally NOT sent — the model only needs the
        // text, and including timestamps tempts it to echo them back into the
        // "translation". They are reattached from the original at save time.
        let mut user_content = String::new();
        if context_start < current_idx {
            user_content.push_str("--- PREVIOUS CONTEXT (DO NOT TRANSLATE) ---\n");
            for i in context_start..current_idx {
                let block = &srt_file.blocks[i];
                user_content.push_str(&format!("[[{}]] {}\n", block.id, to_wire(&block.text)));
            }
            user_content.push_str("--- NEW SUBTITLES TO TRANSLATE ---\n");
        }
        for i in current_idx..end_idx {
            let block = &srt_file.blocks[i];
            user_content.push_str(&format!("[[{}]] {}\n", block.id, to_wire(&block.text)));
        }

        // Spec 7.1: Resolve Target Language for prompt injection
        let target_lang_name = lang::resolve_language(target_lang);

        // Spec 4.3 + Auto-fallback: try each provider in the chain (starting from
        // the last successful one when sticky), each with its own retry budget.
        let start_provider = if sticky { active } else { 0 };
        let mut success = false;
        // Best complete-but-shifted attempt, kept in case no retry does better.
        let mut best_shifted: Option<(Misalignment, usize, usize, HashMap<usize, String>)> = None;

        'providers: for p in start_provider..chain.len() {
            let nick = &chain[p].0;
            let pcfg: &ApiConfig = chain[p].1;
            let pkey: &String = chain[p].2;

            // Spec 3.3: Construct prompt using THIS provider's template.
            let system_prompt = format!(
                "{}\n{}",
                pcfg.translation_prompt
                    .replace("{TargetLanguage}", &target_lang_name)
                    .replace("{GlossaryPrompt}", "")
                    .trim_end(),
                FORMAT_RULES
            );

            let max_retries = pcfg.translation_max_retries.unwrap_or(3).max(1);
            let retry_delay = pcfg.translation_retry_delay.unwrap_or(5000);

            let mut attempt = 0;
            while attempt < max_retries {
                sleep(Duration::from_millis(pcfg.rate_limit_delay)).await;

                match llm::call_llm(&client, pcfg, pkey, &system_prompt, &user_content, debug, current_idx).await {
                    Ok(response_text) => {
                        let mut batch_map = parse_response(&response_text);

                        // Spec 5.3: Source Detection via ID [[99999999]]
                        if let Some(lang) = batch_map.remove(&99999999) {
                            let weight = end_idx - current_idx;
                            *language_votes.entry(lang.trim().to_string()).or_insert(0) += weight;
                        }

                        // Merge any translations we got into the running map.
                        for i in current_idx..end_idx {
                            let block_id = srt_file.blocks[i].id;
                            if let Some(translated_text) = batch_map.remove(&block_id) {
                                processed_map.insert(block_id, from_wire(&translated_text));
                            }
                        }

                        // Count what's STILL missing (across all prior attempts),
                        // not just this response — so partial successes accumulate.
                        let missing = (current_idx..end_idx)
                            .filter(|i| !processed_map.contains_key(&srt_file.blocks[*i].id))
                            .count();

                        // All IDs present is not enough: a split/merged cue shifts
                        // every later translation onto the wrong ID. Reject and retry.
                        if missing == 0 {
                            if let Some((m, a, b)) = check_batch(&srt_file, &processed_map, context_start, current_idx, end_idx) {
                                println!(
                                    "Batch {}-{}: translations look shifted against their cues around #{}-#{} (via '{}', attempt {}/{}); retrying...",
                                    current_idx, end_idx, a, b, nick, attempt + 1, max_retries
                                );
                                let attempt_map: HashMap<usize, String> = (current_idx..end_idx)
                                    .filter_map(|i| {
                                        let id = srt_file.blocks[i].id;
                                        processed_map.remove(&id).map(|t| (id, t))
                                    })
                                    .collect();
                                if best_shifted.as_ref().is_none_or(|(bm, ..)| m.bad_windows < bm.bad_windows) {
                                    best_shifted = Some((m, a, b, attempt_map));
                                }
                                attempt += 1;
                                continue;
                            }
                            if active != p {
                                println!("Batch {}-{}: using fallback provider '{}'.", current_idx, end_idx, nick);
                                active = p;
                            }
                            success = true;
                            break 'providers;
                        } else if debug {
                            println!("Warning: {} missing in batch {}-{} via '{}'. Retrying...", missing, current_idx, end_idx, nick);
                        }
                        attempt += 1;
                    },
                    Err(e) => {
                        println!("Provider '{}' error on batch {}-{} (attempt {}/{}): {}", nick, current_idx, end_idx, attempt + 1, max_retries, e);
                        attempt += 1;
                        if attempt < max_retries {
                            sleep(Duration::from_millis(retry_delay)).await;
                        }
                    }
                }
            }

            // This provider is exhausted; announce the switch if another remains.
            if p + 1 < chain.len() {
                println!("Provider '{}' exhausted after {} attempts; falling back to '{}'...", nick, max_retries, chain[p + 1].0);
            }
        }

        // Every attempt came back complete but shifted: keep the least-shifted
        // one rather than failing the whole file, and say where to look.
        if !success {
            if let Some((_, a, b, attempt_map)) = best_shifted.take() {
                println!(
                    "Warning: batch {}-{} still looked shifted after all retries; kept the best attempt. Check cues #{}-#{} in the output.",
                    current_idx, end_idx, a, b
                );
                processed_map.extend(attempt_map);
                success = true;
            }
        }

        if !success {
            let names: Vec<&str> = chain.iter().map(|(n, _, _)| n.as_str()).collect();
            bail!("Failed to translate batch {}-{} with all providers [{}].", current_idx, end_idx, names.join(", "));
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
        let cache_file = SrtFile { blocks: cache_blocks, encoding: SrtEncoding::Utf8 };
        cache_file.save(&cache_path)?;

        // Early exit: if the source is already in the target language there is
        // nothing to translate. Decide as soon as the model reports a language
        // (typically the very first batch) so we don't burn the whole file.
        if skip_if_source_is_target {
            if let Some((detected, _)) = language_votes.iter().max_by_key(|(_, v)| **v) {
                if language_matches_target(detected, target_lang) {
                    pb.finish_and_clear();
                    println!("Source language is already '{}' — skipping (nothing to translate).", detected);
                    fs::remove_file(&cache_path).ok();
                    return Ok(TranslationOutcome::SourceIsTarget);
                }
            }
        }

        current_idx = end_idx;
        pb.set_position(current_idx as u64);
    }

    pb.finish_with_message("Translation completed!");

    // Capture which provider/model finished the file (the last active one).
    let used_provider = chain[active].0.clone();
    let used_model = chain[active].1.model.clone();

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

    let final_srt = SrtFile { blocks: final_blocks, encoding: source_encoding };
    final_srt.save(&final_output_path)?;
    
    // Spec 6.3: Cleanup cache file after a successful save
    fs::remove_file(cache_path).ok();
    
    println!("Saved to: {:?}", final_output_path);

    Ok(TranslationOutcome::Completed(CompletionInfo {
        detected_source,
        provider_nick: Some(used_provider),
        model: Some(used_model),
    }))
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