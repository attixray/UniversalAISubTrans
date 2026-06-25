//! ffprobe wrapper: enumerate internal subtitle streams and read the duration.
//! Used by standalone media-file mode (`uaist -i movie.mkv`).

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug)]
pub struct ProbeResult {
    pub duration_seconds: u64,
    pub subtitle_streams: Vec<SubStream>,
}

#[derive(Debug, Clone)]
pub struct SubStream {
    pub index: i32,
    pub codec: Option<String>,
    pub language: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<RawStream>,
    #[serde(default)]
    format: Option<RawFormat>,
}

#[derive(Deserialize)]
struct RawStream {
    index: i32,
    #[serde(default)]
    codec_type: Option<String>,
    #[serde(default)]
    codec_name: Option<String>,
    #[serde(default)]
    tags: Option<Tags>,
}

#[derive(Deserialize)]
struct Tags {
    #[serde(default)]
    language: Option<String>,
}

#[derive(Deserialize)]
struct RawFormat {
    #[serde(default)]
    duration: Option<String>,
}

pub fn run(ffprobe_path: &str, media: &Path) -> Result<ProbeResult> {
    let output = Command::new(ffprobe_path)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(media)
        .output()
        .with_context(|| format!("Failed to launch ffprobe at '{}'", ffprobe_path))?;

    if !output.status.success() {
        bail!(
            "ffprobe failed for '{}' (exit {:?})",
            media.display(),
            output.status.code()
        );
    }

    let parsed: FfprobeOutput = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Failed to parse ffprobe JSON for '{}'", media.display()))?;

    let duration_seconds = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_ref())
        .and_then(|d| d.parse::<f64>().ok())
        .map(|d| d as u64)
        .unwrap_or(0);

    let subtitle_streams = parsed
        .streams
        .into_iter()
        .filter(|s| s.codec_type.as_deref() == Some("subtitle"))
        .map(|s| SubStream {
            index: s.index,
            codec: s.codec_name,
            language: s.tags.and_then(|t| t.language),
        })
        .collect();

    Ok(ProbeResult {
        duration_seconds,
        subtitle_streams,
    })
}

/// Text-based subtitle codecs that ffmpeg can extract into .srt.
pub fn is_text_codec(codec: Option<&str>) -> bool {
    matches!(
        codec.map(|c| c.to_lowercase()).as_deref(),
        Some("subrip") | Some("srt") | Some("ass") | Some("ssa") | Some("webvtt") | Some("vtt")
    )
}

/// Map an ffprobe codec name to the codec string the extraction logic expects.
pub fn payload_codec(codec: Option<&str>) -> String {
    match codec.map(|c| c.to_lowercase()).as_deref() {
        Some("ass") | Some("ssa") => "ass",
        Some("webvtt") | Some("vtt") => "vtt",
        _ => "subrip",
    }
    .to_string()
}
