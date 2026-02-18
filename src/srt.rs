use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use anyhow::Result;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleBlock {
    pub id: usize,
    pub time_line: String,
    pub text: String,
}

pub struct SrtFile {
    pub blocks: Vec<SubtitleBlock>,
}

impl SrtFile {
    pub fn parse(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)?;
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
        Ok(SrtFile { blocks })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut output = String::new();
        for block in &self.blocks {
            output.push_str(&format!("{}\n{}\n{}\n\n", block.id, block.time_line, block.text));
        }
        fs::write(path, output)?;
        Ok(())
    }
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
}