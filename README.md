# Universal AI Subtitle Translator (uaist)

**uaist** is a high-performance, Rust-based CLI tool that translates SRT subtitles
using modern Large Language Models (LLMs) — Google Gemini, Mistral, Cerebras,
OpenRouter, Groq, and any OpenAI-compatible API.

Unlike basic line-by-line translators, `uaist` uses a **sliding window context**
approach for conversational continuity and context-aware translations.

## 🚀 Key Features

* **Context-Aware Translation:** Maintains a sliding window of previous subtitle blocks so the model understands the ongoing context.
* **Multi-Provider with Auto-Fallback:** Switch providers via "Nicks"; if one hits quota/rate limits, uaist automatically falls back through a configurable chain (`Fallbacks` / `StickyFallback`). A preferred-but-keyless provider is skipped gracefully.
* **Direct Media Support:** Point it at an `.mkv`/`.mp4` and it probes (`ffprobe`), picks the best source subtitle (internal track or sibling `.srt`), extracts (`ffmpeg`), and translates. No state files are left behind: the extracted track is kept as a regular `<name>.<lang>.srt` next to the translation.
* **Smart Batch Recovery & Resume:** Retries incomplete batches; a `<name>.<target>.cache` file lets an interrupted run resume from the last completed batch.
* **Source Detection & Filename Fixing:** Detects the source language and intelligently renames the output (e.g. `movie.ger.srt` → `movie.hun.srt`). Skips work when the source is already in the target language.
* **Retranslate & Scripting:** `--retranslate` regenerates an existing subtitle with a better model; `--json` emits a machine-readable result line for the [`uaiscan`](../UniversalAISubScanner) library scanner.

> **Note:** the `--make-glossary` flag and `MakeGlossaryPrompt` / `GlossaryContextLimit`
> settings are reserved for a planned feature and currently have no effect.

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

The result is `Inception.2010.1080p.hun.srt`, plus the extracted source track kept
as `Inception.2010.1080p.eng.srt`. An existing `<name>.<target>.srt` means "done",
so re-running over a whole folder skips finished videos.

**Exit codes (media mode)** — useful for scripting / [`uaiscan`](../UniversalAISubScanner):
`0` translated · `2` target already present · `3` no translatable source · `1` error.

### Plugin mode (media servers)

`uaist --pluginmode <payload.json>` is unchanged — for Emby/Jellyfin/Plex
triggers that pass a pre-enumerated stream list.