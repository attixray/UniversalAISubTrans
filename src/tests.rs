#[cfg(test)]
mod tests {
    use crate::lang;
    use crate::srt::parse_response;
    use crate::translator::find_unique_filename;
    use std::fs;

    // Spec 6.2: Test Intelligent Filename Generation
    #[test]
    fn test_possible_codes_resolution() {
        // Test standard ISO resolution
        let codes = lang::get_possible_codes("Hungarian");
        assert!(codes.contains(&"hun".to_string()));
        assert!(codes.contains(&"hu".to_string()));

        // Test explicit bibliographic mappings
        let codes_de = lang::get_possible_codes("German");
        assert!(codes_de.contains(&"ger".to_string()));
        assert!(codes_de.contains(&"deu".to_string()));
    }

    // Spec 4.1 & 4.3: Test SRT Response Parsing
    #[test]
    fn test_parse_llm_response() {
        let response = "[[99999999]] English\n[[1]] Hello\n[[2]] World";
        let map = parse_response(response);
        
        assert_eq!(map.get(&99999999).unwrap(), "English");
        assert_eq!(map.get(&1).unwrap(), "Hello");
        assert_eq!(map.get(&2).unwrap(), "World");
    }

    // Spec 6.3: Test Auto-incrementing unique filenames
    #[test]
    fn test_unique_filename_generation() {
        let temp_dir = std::env::temp_dir();
        let base_path = temp_dir.join("test_movie.hun.srt");
        
        // Ensure clean state
        let _ = fs::remove_file(&base_path);
        let first_v = find_unique_filename(base_path.clone());
        assert_eq!(first_v, base_path);

        // Create a dummy file to force increment
        fs::write(&base_path, "dummy").unwrap();
        let second_v = find_unique_filename(base_path.clone());
        assert!(second_v.to_string_lossy().contains("(1)"));

        let _ = fs::remove_file(&base_path);
    }

    // Spec 7.1: Test Custom Language Mapping
    #[test]
    fn test_resolve_language_fallback() {
        // Test that unknown codes return themselves
        assert_eq!(lang::resolve_language("unknown_code"), "unknown_code");
        // Test standard ISO
        assert_eq!(lang::resolve_language("eng"), "English");
    }
}