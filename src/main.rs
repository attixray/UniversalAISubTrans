mod config;
mod llm;
mod srt;
mod lang;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::sleep;
use std::collections::HashMap;

use crate::config::AppConfig;
use crate::srt::{SrtFile, SubtitleBlock};

/// Universal AI Subtitle Translator
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Input SRT file path
    #[arg(required = true)]
    input_file_path: PathBuf,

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
    // 1. Immediate Output: App Header
    println!("Universal AI Subtitle Translator v3.2");
    println!("--------------------------------------");

    // 2. Parse CLI Arguments
    let args = Args::parse();
    let srt_path = args.input_file_path.clone();

    // 3. Load Configuration
    print!("Loading configuration... ");
    let mut config = AppConfig::load()?;
    config.merge_api_keys()?;
    println!("Done.");

    // Determine Language
    let target_lang_code = args.target_language.unwrap_or(config.default_target_language.clone());
    let full_lang_name = lang::resolve_language(&target_lang_code);

    // Determine Provider
    let nick = args.provider_nick.unwrap_or(config.default_provider_nick.clone());
    let api_config = config.api_configs.iter()
        .find(|c| c.nick == nick)
        .context(format!("Provider nick '{}' not found in settings.", nick))?;

    let api_key = config.api_keys.get(&nick)
        .context(format!("No API key found for provider '{}'. Check 'uaist_api_keys.json'.", nick))?;

    // Progressive Output
    println!("Input File: {:?}", srt_path.file_name().unwrap_or_default());
    println!("Target:     {}", full_lang_name);
    println!("Provider:   {} ({})", api_config.nick, api_config.model);
    println!("--------------------------------------");

    // 4. Parse SRT
    print!("Parsing SRT file... ");
    let srt_file = SrtFile::parse(&srt_path)
        .with_context(|| format!("Failed to parse SRT file: {:?}", srt_path))?;
    println!("Done. ({} blocks found)", srt_file.blocks.len());

    // ---------------------------------------------------------
    // NEW FEATURE: Glossary Generation
    // ---------------------------------------------------------
    let glossary_path = srt_path.with_extension("glossprompt");

    if args.make_glossary {
        let glossary_prompt_template = api_config.make_glossary_prompt.as_ref()
            .ok_or_else(|| anyhow!("Configuration Error: The provider '{}' is missing the 'MakeGlossaryPrompt' field in uaist_settings.json.", nick))?;

        println!("\nGenerating glossary using LLM...");
        
        let full_text: String = srt_file.blocks.iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<&str>>()
            .join("\n");

        let glossary_response = llm::call_llm(
            api_config,
            api_key,
            glossary_prompt_template, 
            &full_text
        ).await.context("Failed to generate glossary from LLM")?;

        std::fs::write(&glossary_path, &glossary_response)
            .context("Failed to save glossary file")?;
            
        println!("Glossary prompt saved to: {:?}", glossary_path);
        println!("Starting translation using the new glossary...\n");
    }

    // Load Glossary
    let glossary_content = if glossary_path.exists() {
        println!("Loaded glossary prompt from: {:?}", glossary_path);
        std::fs::read_to_string(&glossary_path).unwrap_or_default()
    } else {
        String::new()
    };

    // Load Cache if exists
    let cache_path = srt_path.with_extension("srt.cache.json");
    let mut processed_blocks: Vec<SubtitleBlock> = if cache_path.exists() {
        let file = std::fs::File::open(&cache_path)?;
        serde_json::from_reader(file)?
    } else {
        Vec::new()
    };
    
    let total_blocks = srt_file.blocks.len();
    let pb = ProgressBar::new(total_blocks as u64);
    
    pb.set_style(ProgressStyle::default_bar()
        .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {msg}")?
        .progress_chars("#>-"));
        
    pb.enable_steady_tick(Duration::from_millis(100));
    pb.set_position(processed_blocks.len() as u64);

    let mut source_lang_votes: HashMap<String, usize> = HashMap::new();

    // 3. Main Loop
    while processed_blocks.len() < total_blocks {
        let current_idx = processed_blocks.len();
        
        let overlap_count = api_config.window_overlap;
        let start_overlap_idx = current_idx.saturating_sub(overlap_count);
        let needed = total_blocks - current_idx;
        let batch_size = api_config.batch_size.min(needed);
        let end_batch_idx = current_idx + batch_size;

        pb.set_message(format!("[ {}..{} / {} ]", current_idx, end_batch_idx, total_blocks));

        let context_blocks = &srt_file.blocks[start_overlap_idx..current_idx];
        let new_blocks = &srt_file.blocks[current_idx..end_batch_idx];
        
        let mut prompt_blocks = Vec::new();
        prompt_blocks.extend_from_slice(context_blocks);
        prompt_blocks.extend_from_slice(new_blocks);

        let system_prompt = api_config.translation_prompt
            .replace("{TargetLanguage}", &full_lang_name)
            .replace("{GlossaryPrompt}", &glossary_content);

        let mut user_text = String::new();
        for block in prompt_blocks {
            user_text.push_str(&format!("[[{}]] {}\n", block.id, block.text));
        }

        if args.debug {
            std::fs::create_dir_all("./debug")?;
            std::fs::write(format!("./debug/batch_{}_prompt.txt", current_idx), &user_text)?;
        }

        let response_text = llm::call_llm(
            api_config, 
            api_key, 
            &system_prompt, 
            &user_text
        ).await?;

        if args.debug {
            std::fs::write(format!("./debug/batch_{}_response.txt", current_idx), &response_text)?;
        }

        let mut parsed_map = srt::parse_response(&response_text);
        
        // CHECK FOR SOURCE LANG ID [[99999999]]
        if let Some(detected_lang) = parsed_map.remove(&99999999) {
            let clean_lang = detected_lang.trim().to_lowercase();
            let clean_lang = clean_lang.replace('.', "");
            // CHANGED: Use batch_size for weighting
            *source_lang_votes.entry(clean_lang).or_insert(0) += batch_size;
        }

        let mut success_count = 0;
        
        for i in 0..batch_size {
            let expected_real_idx = current_idx + i;
            if expected_real_idx >= srt_file.blocks.len() { break; }
            let expected_id = srt_file.blocks[expected_real_idx].id;

            if let Some(translated_text) = parsed_map.get(&expected_id) {
                let mut new_block = srt_file.blocks[expected_real_idx].clone();
                new_block.text = translated_text.clone();
                processed_blocks.push(new_block);
                success_count += 1;
            } else {
                break;
            }
        }

        if success_count == 0 {
            pb.println(format!("Error: LLM returned 0 valid blocks at index {}. Retrying...", current_idx));
            sleep(Duration::from_secs(2)).await; 
            continue; 
        }

        let cache_file = std::fs::File::create(&cache_path)?;
        serde_json::to_writer(cache_file, &processed_blocks)?;

        pb.inc(success_count as u64);
        sleep(Duration::from_millis(api_config.rate_limit_delay)).await;
    }

    pb.finish_with_message("Translation Complete");

    // 5. Finish: Smart Filename Generation
    let most_likely_source = source_lang_votes.iter()
        .max_by_key(|&(_, count)| count)
        .map(|(lang, _)| lang.clone());

    let output_path = if let Some(source_name) = most_likely_source {
        println!("Detected Source Language: {}", source_name);
        
        let mut possible_codes = Vec::new();
        possible_codes.push(source_name.clone()); 
        
        let lower_name = source_name.to_lowercase();

        if let Some(iso) = isolang::Language::from_name(&source_name) {
            possible_codes.push(iso.to_639_1().unwrap_or("").to_string());
            possible_codes.push(iso.to_639_3().to_string());
        }

        // Explicit mappings
        match lower_name.as_str() {
            "german" | "deu" | "ger" => possible_codes.push("ger".to_string()),
            "french" | "fra" | "fre" => possible_codes.push("fre".to_string()),
            "spanish" | "spa" | "es" => possible_codes.push("spa".to_string()),
            "italian" | "ita" | "it" => possible_codes.push("ita".to_string()),
            "japanese" | "jpn" => possible_codes.push("jpn".to_string()),
            "chinese" | "zho" | "chi" => possible_codes.push("chi".to_string()),
            "dutch" | "nld" | "dut" => possible_codes.push("dut".to_string()),
            "russian" | "rus" => possible_codes.push("rus".to_string()),
            "hungarian" | "hun" => possible_codes.push("hun".to_string()),
            "english" | "eng" => possible_codes.push("eng".to_string()),
            _ => {}
        }
        
        // Add mapped codes if isolang returned technical code
        let current_codes = possible_codes.clone();
        for code in current_codes {
            match code.as_str() {
                "deu" => possible_codes.push("ger".to_string()),
                "fra" => possible_codes.push("fre".to_string()),
                "zho" => possible_codes.push("chi".to_string()),
                "nld" => possible_codes.push("dut".to_string()),
                "ron" => possible_codes.push("rum".to_string()),
                "ell" => possible_codes.push("gre".to_string()),
                _ => {}
            }
        }

        // CHANGED: Logic to handle casing preservation (e.g. .sRt)
        // 1. Get the original full filename (e.g., "Movie.Ger.sRt")
        let original_filename = srt_path.file_name().unwrap().to_string_lossy().to_string();
        
        // 2. Separate extension if exists (e.g., base="Movie.Ger", ext=".sRt")
        let (base_name, extension) = if let Some(idx) = original_filename.rfind('.') {
            if idx > 0 {
                (&original_filename[..idx], &original_filename[idx..])
            } else {
                (original_filename.as_str(), "")
            }
        } else {
            (original_filename.as_str(), "")
        };

        let mut new_base = base_name.to_string();
        let mut replaced = false;

        // 3. Try to strip source code from base_name (e.g. "Movie.Ger")
        for code in possible_codes {
            if code.is_empty() { continue; }
            let suffix = format!(".{}", code); // e.g. ".German"
            
            // Case-insensitive check
            if new_base.to_lowercase().ends_with(&suffix.to_lowercase()) {
                let new_len = new_base.len() - suffix.len();
                new_base.truncate(new_len);
                replaced = true;
                break;
            }
        }

        // 4. Construct final: NewBase + .Target + OriginalExt
        // e.g. "Movie" + ".hun" + ".sRt"
        let final_name = if replaced {
            format!("{}.{}{}", new_base, target_lang_code, extension)
        } else {
            // Fallback: OriginalBase + .Target + OriginalExt
            // "Movie.Ger" + ".hun" + ".sRt"
            format!("{}.{}{}", base_name, target_lang_code, extension)
        };
        
        srt_path.with_file_name(final_name)

    } else {
        // Fallback if detection failed
        let original_filename = srt_path.file_name().unwrap().to_string_lossy().to_string();
        // Insert target code before last dot
         if let Some(idx) = original_filename.rfind('.') {
            let (base, ext) = original_filename.split_at(idx);
            srt_path.with_file_name(format!("{}.{}{}", base, target_lang_code, ext))
        } else {
            srt_path.with_file_name(format!("{}.{}", original_filename, target_lang_code))
        }
    };

    let final_srt = SrtFile { blocks: processed_blocks };
    final_srt.save(&output_path)?;
    std::fs::remove_file(cache_path).ok();
    
    println!("Saved to: {:?}", output_path);

    Ok(())
}