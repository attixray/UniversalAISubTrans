use std::fs;
use std::env;
use std::collections::HashMap;

// Spec 7.1: Language Resolution
// First try to resolve the full language name by using the uaist_custom_languages.toml 
// Then try to resolve via ISO 639-2 or ISO 639-1. 
// If not successful, use the given language name without decoding it.
pub fn resolve_language(code: &str) -> String {
    // 1. Try Custom File (TOML)
    if let Ok(mut path) = env::current_exe() {
        path.pop();
        // Spec 3.1: File Structure
        path.push("uaist_custom_languages.toml");
        
        if path.exists() {
            if let Ok(content) = fs::read_to_string(path) {
                // Parse directly into a HashMap
                if let Ok(custom_map) = toml::from_str::<HashMap<String, String>>(&content) {
                    // Case-insensitive lookup
                    for (key, val) in custom_map {
                        if key.trim().eq_ignore_ascii_case(code) {
                            return val.trim().to_string();
                        }
                    }
                }
            }
        }
    }

    // 2. Try Isolang (ISO 639-1 / 639-3)
    if let Some(lang) = isolang::Language::from_639_1(code) {
        return lang.to_name().to_string();
    }
    if let Some(lang) = isolang::Language::from_639_3(code) {
        return lang.to_name().to_string();
    }

    code.to_string()
}

// Spec 6.2: Intelligent Filename Generation (Standalone mode)
// Resolve the Winner Name to a list of possible codes to support common subtitle conventions.
pub fn get_possible_codes(source_name: &str) -> Vec<String> {
    let mut codes = Vec::new();
    codes.push(source_name.to_string());
    
    let lower_name = source_name.to_lowercase();

    // Get ISO codes
    if let Some(iso) = isolang::Language::from_name(source_name) {
        codes.push(iso.to_639_1().unwrap_or("").to_string());
        codes.push(iso.to_639_3().to_string());
    }

    // Spec 6.2: Explicit Mappings (Bibliographic/Subtitle conventions)
    match lower_name.as_str() {
        "german" | "deu" | "ger" => codes.push("ger".to_string()),
        "french" | "fra" | "fre" => codes.push("fre".to_string()),
        "spanish" | "spa" | "es" => codes.push("spa".to_string()),
        "italian" | "ita" | "it" => codes.push("ita".to_string()),
        "japanese" | "jpn" => codes.push("jpn".to_string()),
        "chinese" | "zho" | "chi" => codes.push("chi".to_string()),
        "dutch" | "nld" | "dut" => codes.push("dut".to_string()),
        "russian" | "rus" => codes.push("rus".to_string()),
        "hungarian" | "hun" => codes.push("hun".to_string()),
        "english" | "eng" => codes.push("eng".to_string()),
        "romanian" | "ron" | "rum" => codes.push("rum".to_string()),
        "greek" | "ell" | "gre" => codes.push("gre".to_string()),
        _ => {}
    }
    
    // Sort and Deduplicate
    let mut unique_codes: Vec<String> = codes.into_iter()
        .filter(|c| !c.is_empty())
        .collect();
    unique_codes.sort();
    unique_codes.dedup();
    
    unique_codes
}

/// Bibliographic ISO 639-2/B codes, keyed by their ISO 639-3 equivalent. mkv
/// language tags and subtitle filenames conventionally use these (movie.ger.srt).
const BIBLIOGRAPHIC: &[(&str, &str)] = &[
    ("sqi", "alb"), ("hye", "arm"), ("eus", "baq"), ("mya", "bur"), ("zho", "chi"),
    ("ces", "cze"), ("nld", "dut"), ("fra", "fre"), ("kat", "geo"), ("deu", "ger"),
    ("ell", "gre"), ("isl", "ice"), ("mkd", "mac"), ("mri", "mao"), ("msa", "may"),
    ("fas", "per"), ("ron", "rum"), ("slk", "slo"), ("bod", "tib"), ("cym", "wel"),
];

/// The code a subtitle sidecar is named with (`movie.<code>.srt`), from a language
/// name ("English") or code ("en", "eng", "ger"): three letters, bibliographic
/// where that differs (German -> "ger"). None if unrecognized or undetermined.
pub fn sidecar_code(language: &str) -> Option<String> {
    let lower = language.trim().to_lowercase();
    if BIBLIOGRAPHIC.iter().any(|&(_, b)| b == lower) {
        return Some(lower);
    }
    let wanted = lower.clone();
    let iso = isolang::Language::from_639_3(&lower)
        .or_else(|| isolang::Language::from_639_1(&lower))
        .or_else(|| isolang::Language::match_names(move |n| n.eq_ignore_ascii_case(&wanted)).next())
        .or_else(|| (lower == "greek").then_some(isolang::Language::Ell))?; // ISO name: "Modern Greek"
    let code = iso.to_639_3();
    if matches!(code, "und" | "mul" | "mis" | "zxx") {
        return None; // undetermined / multiple / uncoded / no linguistic content
    }
    let code = BIBLIOGRAPHIC.iter().find(|&&(t, _)| t == code).map_or(code, |&(_, b)| b);
    Some(code.to_string())
}