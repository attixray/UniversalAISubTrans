use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use anyhow::{Context, Result, bail};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleBlock {
    pub id: usize,
    pub time_line: String,
    pub text: String,
}

/// Text encoding a subtitle file was read with, so a translated copy can be
/// written back out in the same encoding the source file used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SrtEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

pub struct SrtFile {
    pub blocks: Vec<SubtitleBlock>,
    pub encoding: SrtEncoding,
}

/// Decode raw file bytes to a `String`, detecting UTF-8, UTF-16 LE and
/// UTF-16 BE by their byte-order mark (the standard way subtitle editors and
/// media players signal UTF-16 .srt files; there is no reliable way to detect
/// UTF-16 without one).
fn decode_bytes(bytes: &[u8]) -> Result<(String, SrtEncoding)> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        Ok((decode_utf16(&bytes[2..], false)?, SrtEncoding::Utf16Le))
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        Ok((decode_utf16(&bytes[2..], true)?, SrtEncoding::Utf16Be))
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let text = String::from_utf8(bytes[3..].to_vec())
            .context("File has a UTF-8 BOM but its content isn't valid UTF-8")?;
        Ok((text, SrtEncoding::Utf8Bom))
    } else {
        let text = String::from_utf8(bytes.to_vec())
            .context("File is not valid UTF-8 and no UTF-16 byte-order mark was found")?;
        Ok((text, SrtEncoding::Utf8))
    }
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        bail!("Invalid UTF-16 content: odd number of bytes");
    }
    let units = bytes.chunks_exact(2).map(|c| {
        if big_endian {
            u16::from_be_bytes([c[0], c[1]])
        } else {
            u16::from_le_bytes([c[0], c[1]])
        }
    });
    char::decode_utf16(units)
        .map(|r| r.map_err(|e| anyhow::anyhow!("Invalid UTF-16 content: {:?}", e)))
        .collect()
}

fn encode_utf16(text: &str, big_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(if big_endian { &[0xFE, 0xFF] } else { &[0xFF, 0xFE] });
    for unit in text.encode_utf16() {
        out.extend_from_slice(&if big_endian { unit.to_be_bytes() } else { unit.to_le_bytes() });
    }
    out
}

impl SrtFile {
    pub fn parse(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        let (content, encoding) = decode_bytes(&bytes)?;
        let content = content.replace("\r\n", "\n");
        let parts: Vec<&str> = content.split("\n\n").collect();

        let mut blocks = Vec::new();
        let re_num = Regex::new(r"^\d+$").unwrap();

        for part in parts {
            let lines: Vec<&str> = part.lines().collect();
            if lines.len() < 3 { continue; }

            if let Some(id_str) = lines.first() {
                let clean_id = id_str.trim().trim_start_matches('\u{feff}');
                if re_num.is_match(clean_id) {
                    let id: usize = clean_id.parse().unwrap_or(0);
                    let time_line = lines[1].to_string();
                    let text = lines[2..].join("\n");
                    blocks.push(SubtitleBlock { id, time_line, text });
                }
            }
        }
        Ok(SrtFile { blocks, encoding })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut output = String::new();
        for block in &self.blocks {
            output.push_str(&format!("{}\n{}\n{}\n\n", block.id, block.time_line, block.text));
        }
        let bytes = match self.encoding {
            SrtEncoding::Utf16Le => encode_utf16(&output, false),
            SrtEncoding::Utf16Be => encode_utf16(&output, true),
            SrtEncoding::Utf8Bom => {
                let mut out = vec![0xEF, 0xBB, 0xBF];
                out.extend_from_slice(output.as_bytes());
                out
            }
            SrtEncoding::Utf8 => output.into_bytes(),
        };
        fs::write(path, bytes)?;
        Ok(())
    }
}

/// Marker that stands in for a line break inside one subtitle while it is sent
/// to the model. Every cue then sits on a single `[[ID]] ...` line, so the
/// model has no unlabelled second line it could mistake for the next cue.
pub const WIRE_BREAK: &str = "<br>";

/// Cue text -> single-line form sent to the model.
pub fn to_wire(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(WIRE_BREAK)
}

/// Model output for one cue -> cue text. Accepts `<br>`, `<br/>`, `<br />` in
/// any case and with surrounding spaces; real newlines the model chose to use
/// are kept as they are.
pub fn from_wire(text: &str) -> String {
    let re = Regex::new(r"(?i)\s*<br\s*/?>\s*").unwrap();
    re.replace_all(text.trim(), "\n")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse_response(response: &str) -> HashMap<usize, String> {
    // Removed unused 're' variable here
    
    let mut map = HashMap::new();
    let split_re = Regex::new(r"\[\[(\d+)\]\]").unwrap();
    
    let mut last_idx = 0;
    let mut last_id = None;

    for cap in split_re.captures_iter(response) {
        let match_start = cap.get(0).unwrap().start();
        let id: usize = cap[1].parse().unwrap();

        if let Some(prev_id) = last_id {
             let text = &response[last_idx..match_start];
             map.insert(prev_id, text.trim().to_string());
        }

        last_idx = cap.get(0).unwrap().end();
        last_id = Some(id);
    }

    if let Some(prev_id) = last_id {
        let text = &response[last_idx..];
        map.insert(prev_id, text.trim().to_string());
    }

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_response_complex() {
        let resp = "Sure here is it:\n[[10]] Hello world\n[[11]] This is a \nmultiline text.\n[[12]] #Ending";
        let map = parse_response(resp);
        assert_eq!(map.get(&10).unwrap(), "Hello world");
        assert_eq!(map.get(&11).unwrap(), "This is a \nmultiline text.");
        assert_eq!(map.get(&12).unwrap(), "#Ending");
    }

    #[test]
    fn test_wire_roundtrip() {
        let cue = "And tomorrow, when you're ready,\nyou'll remember.";
        let wire = to_wire(cue);
        assert_eq!(wire, "And tomorrow, when you're ready,<br>you'll remember.");
        assert!(!wire.contains('\n'));
        assert_eq!(from_wire(&wire), cue);
        assert_eq!(from_wire("<i>Egy</i> <BR/> kettő <br /> három"), "<i>Egy</i>\nkettő\nhárom");
        assert_eq!(from_wire("Csak egy sor."), "Csak egy sor.");
    }

    fn sample_srt(path: &Path, bytes: Vec<u8>) {
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn test_parse_utf16_le_bom() {
        let path = std::env::temp_dir().join("uaist_test_utf16le.srt");
        let text = "1\n00:00:01,000 --> 00:00:02,000\nSzia vil\u{e1}g\n\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        sample_srt(&path, bytes);

        let srt = SrtFile::parse(&path).unwrap();
        assert_eq!(srt.encoding, SrtEncoding::Utf16Le);
        assert_eq!(srt.blocks.len(), 1);
        assert_eq!(srt.blocks[0].text, "Szia vil\u{e1}g");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_parse_utf16_be_bom() {
        let path = std::env::temp_dir().join("uaist_test_utf16be.srt");
        let text = "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n";
        let mut bytes = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        sample_srt(&path, bytes);

        let srt = SrtFile::parse(&path).unwrap();
        assert_eq!(srt.encoding, SrtEncoding::Utf16Be);
        assert_eq!(srt.blocks[0].text, "Hello");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_roundtrip_preserves_utf16_encoding() {
        let in_path = std::env::temp_dir().join("uaist_test_roundtrip_in.srt");
        let out_path = std::env::temp_dir().join("uaist_test_roundtrip_out.srt");
        let text = "1\n00:00:01,000 --> 00:00:02,000\n\u{4f60}\u{597d}\n\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        sample_srt(&in_path, bytes);

        let srt = SrtFile::parse(&in_path).unwrap();
        srt.save(&out_path).unwrap();

        let raw = std::fs::read(&out_path).unwrap();
        assert_eq!(&raw[0..2], &[0xFF, 0xFE]);

        let reparsed = SrtFile::parse(&out_path).unwrap();
        assert_eq!(reparsed.encoding, SrtEncoding::Utf16Le);
        assert_eq!(reparsed.blocks[0].text, "\u{4f60}\u{597d}");

        let _ = std::fs::remove_file(&in_path);
        let _ = std::fs::remove_file(&out_path);
    }
}