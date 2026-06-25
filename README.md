# Universal AI Subtitle Translator (uaist)

**uaist** is a high-performance, Rust-based CLI tool designed to translate SRT subtitles using modern Large Language Models (LLMs) like Google Gemini and Groq (Llama 3). 

Unlike basic line-by-line translators, `uaist` uses a **sliding window context** approach to ensure conversational continuity and context-aware translations.

## 🚀 Key Features

* **Context-Aware Translation:** Maintains a sliding window of previous subtitle blocks to ensure the LLM understands the ongoing context.
* **Smart Batch Recovery:** Automatically handles API failures by identifying gaps and retrying only the necessary blocks.
* **Glossary Generation (`-m`):** Can pre-scan the file to generate a glossary of names/terms to *not* translate, preventing "hallucinated" translations of proper nouns.
* **Source Detection & Filename Fixing:** Automatically detects the source language and intelligently renames the output file (e.g., `movie.ger.srt` -> `movie.hun.srt`).
* **Multi-Provider Support:** Seamlessly switch between providers (Gemini, Groq, OpenAI-compatible) using "Nicks".
* **Safety Limits:** Configurable `GlossaryContextLimit` to prevent context window overflows on smaller models.

## 📦 Installation

Ensure you have Rust installed, then build from source:

```bash
git clone [https://github.com/YourUsername/uaist.git](https://github.com/YourUsername/uaist.git)
cd uaist
cargo build --release
```

## 🎬 Usage

### Translate a subtitle file

```bash
uaist -i "movies/Dune.Part.Two.eng.srt" -t hun
```

### Translate directly from a media file (.mkv/.mp4/...)

Point `uaist` at a video and it will probe the file itself (via `ffprobe`),
detect whether the target language is already present, pick the best source
subtitle (internal track or sibling `.srt`), extract it with `ffmpeg`, and
translate:

```bash
uaist -i "Movies/Inception (2010)/Inception.2010.1080p.mkv" -t hun
```

Source selection honours `PreferredSourceLanguages` in `uaist_settings.toml`
(English first by default). `ffprobe`/`ffmpeg` are taken from `FfprobePath` /
`FfmpegPath` (defaulting to bare names on `PATH`).

**Exit codes (media mode)** — useful for scripting / [`uaiscan`](../UniversalAISubScanner):
`0` translated · `2` target already present · `3` no translatable source · `1` error.

### Plugin mode (media servers)

`uaist --pluginmode <payload.json>` is unchanged — for Emby/Jellyfin/Plex
triggers that pass a pre-enumerated stream list.