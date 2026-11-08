# User Manual & Usage Guide

**Universal AI Subtitle Translator (uaist)** is a CLI tool for automated, reliable
subtitle translation. This guide covers the command-line interface, common
workflows, and troubleshooting.

## 🧱 Basic syntax

```
uaist -i <INPUT> [-t <LANG>] [-p <PROVIDER>] [OPTIONS]
```

The input is given with `-i` (it is **not** positional). `<INPUT>` may be an
`.srt` file, a media file (`.mkv`, `.mp4`, …), or a glob pattern.

### Arguments & flags

| Flag | Description |
| --- | --- |
| `-i, --input <INPUT>` | Subtitle/media file or glob pattern (Standalone mode). **Required** unless `--pluginmode` is used. |
| `-t, --target <LANG>` | Target language (e.g. `hun` or `Hungarian`). Defaults to `DefaultTargetLanguage` in the config. |
| `-p, --provider <NICK>` | Provider nick from `uaist_settings.toml`. Defaults to `DefaultProviderNick`. |
| `--retranslate` (alias `--force`) | Re-translate even if a target subtitle already exists, overwriting it. |
| `--json` | Print a machine-readable `@@UAIST_JSON@@ {…}` result line (consumed by `uaiscan`). |
| `--debug` | Save raw LLM prompts/responses to `./debug/`. |
| `--make-glossary` | **Reserved — not yet implemented** (currently a no-op; see note below). |
| `--pluginmode <JSON>` | Headless plugin mode for media servers (see Specification §7.2). |

## 🚀 Common workflows

### 1. Translate a subtitle file

Uses the default provider and target language from `uaist_settings.toml`:

```sh
uaist -i "movies/Dune.Part.Two.eng.srt"
```

The source language is auto-detected, and the output is intelligently renamed
(e.g. `Dune.Part.Two.eng.srt` → `Dune.Part.Two.hun.srt`).

### 2. Translate straight from a media file

Point `uaist` at a video; it probes the file with `ffprobe`, skips if the target
language is already present, picks the best source subtitle (internal track or
sibling `.srt`), extracts it with `ffmpeg`, and translates:

```sh
uaist -i "Movies/Inception (2010)/Inception.2010.1080p.mkv" -t hun
```

Afterwards the folder holds the translation (`Inception.2010.1080p.hun.srt`) and,
if the source was an internal track, that track as a regular subtitle named by its
language (`Inception.2010.1080p.eng.srt`). Nothing else is left behind — see
[Files next to the media](#files-next-to-the-media).

A glob can cover a whole season: `uaist -i "the.*" -t hun`. When the pattern also
catches the files next to the videos (their `.srt` subtitles, `.nfo`, …), only the
videos are processed — each video's job already takes its subtitles into account,
so re-running the same command never re-translates them.

**Media-mode exit codes** (handy for scripting / `uaiscan`):
`0` translated · `2` target already present · `3` no translatable source · `1` error.

### 3. Pick a specific provider

```sh
uaist -i "movie.srt" -p cerebras      # fast, big daily quota
uaist -i "movie.srt" -p mistral       # best quality (the default)
```

If the chosen provider runs into quota/rate limits, uaist automatically falls
back through the provider chain (see [Configuration](Configuration.md)).

### 4. Replace a low-quality translation (`--retranslate`)

If a model produced a poor subtitle, regenerate it with a better one. This
overwrites the existing output; the old output is never fed back as the source:

```sh
uaist -i "Inception.2010.1080p.mkv" -t hun --retranslate -p mistral
```

### 5. Debugging & transparency

```sh
uaist -i "bad_result.srt" --debug
```

* Check `./debug/batch_<N>_prompt.txt` — was the text sent correctly?
* Check `./debug/batch_<N>_response.txt` — did the model refuse or stop early?

## 🧠 Advanced behavior

### Smart resume

If a run crashes, your connection drops, or you press Ctrl+C:

1. **Don't delete** the `<name>.<target>.cache` file written next to the input
   (e.g. `movie.eng.hun.cache`). It is a plain SRT-format cache, not JSON. In
   media mode the extracted track waits beside it as `<name>.uaist.source`.
2. **Re-run the exact same command.**
3. uaist detects the cache and resumes from the last completed batch.

The cache is deleted automatically once the translation finishes successfully.

### Provider auto-fallback

Each provider can declare a `Fallbacks` list. When the active provider exhausts
its retries on a batch (quota / 429 / 5xx / incomplete output), uaist switches to
the next provider and keeps going. A preferred-but-keyless provider (e.g. one you
haven't added a key for yet) is skipped automatically. See
[Configuration](Configuration.md) for `Fallbacks` / `StickyFallback`.

### "Source already in target language" skip

In media/plugin mode, if the chosen source subtitle is already in the target
language (verified by the model on the first batch), uaist stops and reports it as
already present — so an untagged sub that happens to be Hungarian doesn't get
pointlessly "translated" Hungarian→Hungarian. If that source was an internal
track, it is saved as the target subtitle (`<name>.hun.srt`), so the next run skips
the video without asking the model again. (An external `.srt` is left untouched,
so a later run checks it again.)

### Files next to the media

Media mode leaves only regular subtitles next to the video:

| File | What it is |
| --- | --- |
| `<name>.<target>.srt` | The translation. Its presence means "done": later runs skip the video (use `--retranslate` to redo it). |
| `<name>.<lang>.srt` | The extracted internal source track, kept as a normal subtitle and named by its language as verified by the model (e.g. `eng`, `jpn`, `ger`). Not kept if the language is unknown, the name is taken, or an identical file already exists. |

uaist keeps no state or database files. The provider, model and source language
of each translation are printed and reported via `--json` (which `uaiscan` stores
in its catalog). While a run is in progress you may also see `<name>.uaist.source`
and `<name>.uaist.<target>.cache` — the working copy and the resume cache. Both
are removed when the translation finishes.

**Upgrading from an older version:** older versions left `<name>.uaist.state` and
`<name>.uaist.source` files behind. Run uaist over the same videos again (e.g.
`uaist -i "*.mkv" -t hun`): each old pair is converted — the source becomes
`<name>.<lang>.srt` and the state file is deleted — and videos that already have
their translation are skipped without any API call.

### Intelligent filename fixing

When translating an `.srt`, uaist detects the **source** language and rewrites
the output name accordingly:

* **Input:** `Movie.Ger.srt`, command `uaist -i Movie.Ger.srt -t eng`
* **Result:** detects German, removes `.Ger`, writes `Movie.eng.srt`
  (not `Movie.Ger.eng.srt`).

Works for common bibliographic codes (`ger`, `fre`, `chi`, …). If the output name
already exists it auto-increments (`Movie.hun (1).srt`) instead of overwriting.

### Note on the glossary flag

`--make-glossary` and the `MakeGlossaryPrompt` / `GlossaryContextLimit` settings
are **placeholders for a planned feature** and currently have **no effect** — the
`{GlossaryPrompt}` placeholder in the translation prompt is replaced with an empty
string. They are kept for forward compatibility; don't rely on glossary behavior
yet.
