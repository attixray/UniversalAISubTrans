# Configuration Guide

**uaist** is configured with TOML files located in the **same directory as the
executable** (`uaist.exe`). The build copies the working `uaist_settings.toml`
into `dist/` and `target/release/`.

## 1. Global settings (`uaist_settings.toml`)

### Global fields

| Field | Description | Example |
| --- | --- | --- |
| `DefaultProviderNick` | Provider profile used when `-p` is not given. If its key is missing, the chain falls through to the first available provider. | `"mistral"` |
| `DefaultTargetLanguage` | Target language used when `-t` is not given. | `"hun"` |

### Media handling (optional — for `.mkv`/`.mp4` input + plugin mode)

| Field | Description | Default |
| --- | --- | --- |
| `FfprobePath` | ffprobe binary used to probe media. | `"ffprobe"` (PATH) |
| `FfmpegPath` | ffmpeg binary used to extract subtitle tracks. | `"ffmpeg"` (PATH) |
| `PreferredSourceLanguages` | Source languages to prefer, most-preferred first. | `[]` |
| `ForcedSubDetectionThreshold` | Min SRT bytes-per-minute; smaller tracks are treated as "forced" and skipped. | `80` |

### Provider profiles (`[[ApiConfigs]]`)

Define one block per profile. **Required** fields: `Nicks`, `Provider`,
`Endpoint`, `Model`, `BatchSize`, `WindowOverlap`, `RateLimitDelay`,
`TranslationPrompt`.

| Field | Type | Description |
| --- | --- | --- |
| `Nicks` | `[String]` | Identifiers for this profile, e.g. `["gemini", "gemini1"]`. Each nick needs a matching key in `uaist_api_keys.toml`. |
| `Provider` | String | API standard: `"Gemini"`, `"Groq"`, or `"OpenAI"`. Any OpenAI-compatible `/chat/completions` service uses `"OpenAI"`. |
| `Endpoint` | String | Full HTTP API URL. |
| `Model` | String | Model id sent to the API (ignored by `"Gemini"`, which encodes the model in the endpoint). |
| `BatchSize` | Integer | New subtitle blocks per request. |
| `WindowOverlap` | Integer | Previous blocks sent as context. |
| `RateLimitDelay` | Integer | Milliseconds between requests (avoids 429s). |
| `TranslationMaxRetries` | Integer? | Retries on a batch before falling back (default 3). |
| `TranslationRetryDelay` | Integer? | Milliseconds between those retries (default 5000). |
| `Fallbacks` | `[String]`? | Other provider nicks to try when this one is exhausted (quota/429/5xx/incomplete). Only the active provider's list is used. |
| `StickyFallback` | Bool? | `true` (default): once fallen back, stay there for the rest of the file. `false`: retry this provider first on every new batch. |
| `TranslationPrompt` | String | System prompt. Must instruct the model to emit the source language as `[[99999999]] LANGUAGE`. `{TargetLanguage}` and `{GlossaryPrompt}` are substituted (`{GlossaryPrompt}` → empty for now). |
| `MakeGlossaryPrompt` | String? | **Reserved — not yet implemented.** |
| `GlossaryContextLimit` | Integer? | **Reserved — not yet implemented.** |

### Bundled providers (June 2026)

All of these are free-tier; OpenAI-compatible ones drop in with `Provider = "OpenAI"`.

| Nick | Provider | Model | Notes |
| --- | --- | --- | --- |
| `mistral` | OpenAI | `mistral-large-latest` | **Default.** Best quality; ~1B tokens/month but low RPM (tuned slow). |
| `gemini` / `gemini1` | Gemini | `gemini-3.5-flash` | Latest free Flash. |
| `geminilite` | Gemini | `gemini-3.1-flash-lite` | Faster, higher daily quota. |
| `cerebras` | OpenAI | `llama-3.3-70b` | ~1M tokens/day, very fast; ~8K context → small `BatchSize`. |
| `openrouter` | OpenAI | `openrouter/free` | Auto-routes to an available free model. |
| `groq` | Groq | `llama-3.3-70b-versatile` | Fast Llama. |

The default chain is `mistral → gemini → geminilite → cerebras → openrouter → groq`;
providers without a key are skipped silently.

## 2. API keys (`uaist_api_keys.toml`)

Maps each **Nick** to its secret key. **Git-ignored — never commit it.** A Google
AI Studio key works for any Gemini model, so it can be reused for the Flash and
Flash-Lite nicks.

```toml
gemini      = "AIzaSy_YOUR_GOOGLE_KEY"
gemini1     = "AIzaSy_YOUR_BACKUP_KEY"
geminilite  = "AIzaSy_YOUR_GOOGLE_KEY"
geminilite1 = "AIzaSy_YOUR_BACKUP_KEY"
groq        = "gsk_YOUR_GROQ_KEY"
# Paste these to activate the optional fallbacks (until then they're skipped):
# cerebras   = "csk-..."        # https://cloud.cerebras.ai
# openrouter = "sk-or-v1-..."   # https://openrouter.ai/keys
# mistral    = "..."            # https://console.mistral.ai
```

See `uaist_api_keys.SAMPLE.toml` for the committed template.

## 3. Custom languages (`uaist_custom_languages.toml`)

*(Optional)* Maps short codes to full names for the filename-fixing / language
resolution feature. Lookup is case-insensitive.

```toml
kln  = "Klingon"
magy = "Magyar"
srb  = "Serbian"
```
