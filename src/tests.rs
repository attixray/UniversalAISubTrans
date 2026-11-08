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

    // --- Media-mode helpers (standalone .mkv support) ------------------------

    #[test]
    fn test_is_media_file() {
        use crate::is_media_file;
        use std::path::Path;
        assert!(is_media_file(Path::new("Movie.2026.1080p.mkv")));
        assert!(is_media_file(Path::new("Clip.mp4")));
        assert!(is_media_file(Path::new("UPPER.MKV"))); // case-insensitive
        assert!(!is_media_file(Path::new("Movie.eng.srt")));
        assert!(!is_media_file(Path::new("notes.txt")));
        assert!(!is_media_file(Path::new("no_extension")));
    }

    #[test]
    fn test_sub_lang_token() {
        use crate::sub_lang_token;
        // Plain trailing language token after the video stem.
        assert_eq!(sub_lang_token("Movie.eng", "Movie").as_deref(), Some("eng"));
        assert_eq!(sub_lang_token("Movie.hu", "Movie").as_deref(), Some("hu"));
        // Modifier tokens (forced/sdh/...) are skipped to reach the language.
        assert_eq!(sub_lang_token("Movie.eng.forced", "Movie").as_deref(), Some("eng"));
        assert_eq!(sub_lang_token("Movie.hun.sdh", "Movie").as_deref(), Some("hun"));
        // Separators other than '.' are normalized.
        assert_eq!(sub_lang_token("Movie_ger", "Movie").as_deref(), Some("ger"));
        // No language part -> None.
        assert_eq!(sub_lang_token("Movie", "Movie"), None);
        // Non-matching prefix still finds the trailing token (no panic).
        assert_eq!(sub_lang_token("Other.de", "Movie").as_deref(), Some("de"));
    }

    #[test]
    fn test_probe_is_text_codec() {
        use crate::probe::is_text_codec;
        assert!(is_text_codec(Some("subrip")));
        assert!(is_text_codec(Some("ass")));
        assert!(is_text_codec(Some("SSA"))); // case-insensitive
        assert!(is_text_codec(Some("webvtt")));
        // Image-based subtitle codecs are not text.
        assert!(!is_text_codec(Some("hdmv_pgs_subtitle")));
        assert!(!is_text_codec(Some("dvd_subtitle")));
        assert!(!is_text_codec(None));
    }

    #[test]
    fn test_probe_payload_codec() {
        use crate::probe::payload_codec;
        assert_eq!(payload_codec(Some("ass")), "ass");
        assert_eq!(payload_codec(Some("ssa")), "ass");
        assert_eq!(payload_codec(Some("webvtt")), "vtt");
        assert_eq!(payload_codec(Some("vtt")), "vtt");
        assert_eq!(payload_codec(Some("subrip")), "subrip");
        assert_eq!(payload_codec(None), "subrip"); // sensible default
    }

    // --- Sidecars next to media files (no state file) ------------------------

    #[test]
    fn test_sidecar_code() {
        use crate::lang::sidecar_code;
        // Names (as the model reports them) and codes all map to one code.
        assert_eq!(sidecar_code("English").as_deref(), Some("eng"));
        assert_eq!(sidecar_code("english").as_deref(), Some("eng"));
        assert_eq!(sidecar_code("eng").as_deref(), Some("eng"));
        assert_eq!(sidecar_code("en").as_deref(), Some("eng"));
        assert_eq!(sidecar_code("hu").as_deref(), Some("hun"));
        // Bibliographic codes win where they differ (mkv/subtitle convention).
        assert_eq!(sidecar_code("German").as_deref(), Some("ger"));
        assert_eq!(sidecar_code("deu").as_deref(), Some("ger"));
        assert_eq!(sidecar_code("ger").as_deref(), Some("ger"));
        assert_eq!(sidecar_code("Chinese").as_deref(), Some("chi"));
        assert_eq!(sidecar_code("Greek").as_deref(), Some("gre"));
        // Unknown or undetermined -> no code.
        assert_eq!(sidecar_code("und"), None);
        assert_eq!(sidecar_code("Elvish gibberish"), None);
    }

    /// A fresh, empty scratch directory for one test.
    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("uaist_test_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const LEGACY_STATE: &str = r#"{
        "used_source_file": "Movie.uaist.source",
        "detected_source_language": "English",
        "subtitles": [{ "path": "Movie.hun.srt", "language": "hun", "claimed_source_language": "eng" }]
    }"#;

    #[test]
    fn test_migrate_legacy_keeps_source_as_named_srt() {
        use crate::migrate_legacy_sidecars;
        let dir = scratch_dir("migrate_keep");
        fs::write(dir.join("Movie.uaist.state"), LEGACY_STATE).unwrap();
        fs::write(dir.join("Movie.uaist.source"), "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();

        migrate_legacy_sidecars(&dir.join("Movie.mkv"));

        assert!(dir.join("Movie.eng.srt").is_file());
        assert!(!dir.join("Movie.uaist.source").exists());
        assert!(!dir.join("Movie.uaist.state").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_migrate_legacy_drops_copied_source() {
        use crate::migrate_legacy_sidecars;
        // The old source was a copy of an external sub: keep only the original.
        let dir = scratch_dir("migrate_copy");
        let sub = "1\n00:00:01,000 --> 00:00:02,000\nHello\n";
        fs::write(dir.join("Movie.srt"), sub).unwrap();
        fs::write(dir.join("Movie.uaist.source"), sub).unwrap();
        fs::write(dir.join("Movie.uaist.state"), LEGACY_STATE).unwrap();

        migrate_legacy_sidecars(&dir.join("Movie.mkv"));

        assert!(dir.join("Movie.srt").is_file());
        assert!(!dir.join("Movie.eng.srt").exists());
        assert!(!dir.join("Movie.uaist.source").exists());
        assert!(!dir.join("Movie.uaist.state").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_glob_work_items_skip_media_sidecars() {
        use crate::glob_work_items;
        // What "the.*" matches in a season folder after a run.
        let dir = scratch_dir("glob");
        for name in [
            "The.Show.S01E01.mkv",
            "The.Show.S01E01.hun.srt",
            "The.Show.S01E01.eng.srt",
            "The.Show.S01E01.uaist.state",
            "The.Show.nfo",
            "The.Other.eng.srt",
        ] {
            fs::write(dir.join(name), "x").unwrap();
        }
        let matched: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        let mut kept: Vec<String> = glob_work_items(matched)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        kept.sort();
        // The video, and a subtitle that belongs to no matched video.
        assert_eq!(kept, ["The.Other.eng.srt", "The.Show.S01E01.mkv"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_settle_source_never_overwrites() {
        use crate::settle_source;
        let dir = scratch_dir("settle");
        let work = dir.join("Movie.uaist.source");

        // Destination taken -> the existing file wins, the working copy goes.
        fs::write(dir.join("Movie.eng.srt"), "existing").unwrap();
        fs::write(&work, "extracted").unwrap();
        settle_source(&work, Some(dir.join("Movie.eng.srt").as_path()), &dir, "Movie");
        assert_eq!(fs::read_to_string(dir.join("Movie.eng.srt")).unwrap(), "existing");
        assert!(!work.exists());

        // Unknown language (no destination) -> nothing is left behind.
        fs::write(&work, "extracted").unwrap();
        settle_source(&work, None, &dir, "Movie");
        assert!(!work.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}