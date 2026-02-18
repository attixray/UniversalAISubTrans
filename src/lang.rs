use std::fs;
use std::env;
// Removed unused import: use std::collections::HashMap;

pub fn resolve_language(code: &str) -> String {
    // 1. Try Custom File
    if let Ok(mut path) = env::current_exe() {
        path.pop();
        path.push("uaist_custom_languages.txt");
        if path.exists() {
            if let Ok(content) = fs::read_to_string(path) {
                for line in content.lines() {
                    if let Some((key, val)) = line.split_once('=') {
                        if key.trim().eq_ignore_ascii_case(code) {
                            return val.trim().to_string();
                        }
                    }
                }
            }
        }
    }

    // 2. Try Isolang (ISO 639-1 or 639-2)
    if let Some(lang) = isolang::Language::from_639_1(code) {
        return lang.to_name().to_string();
    }
    if let Some(lang) = isolang::Language::from_639_3(code) {
        return lang.to_name().to_string();
    }

    // 3. Fallback
    code.to_string()
}