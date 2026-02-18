# **User Manual & Usage Guide**

**Universal AI Subtitle Translator (uaist)** is a CLI tool designed for automation and reliability. This guide covers basic commands, advanced workflows, and troubleshooting.

## **🧱 Basic Syntax**

uaist \[INPUT\_FILE\] \[OPTIONS\]

### **Arguments & Flags**

| **Argument** | **Flag** | **Description** |

| **Input File** | *(Positional)* | The path to the .srt file to translate. |

| **Provider** | \-w, \--with | Use a specific provider **Nick** defined in your settings (e.g., \-w groq). |

| **Language** | \-l, \--lang | Target language code (e.g., \-l hun, \-l spa). Defaults to settings. |

| **Glossary** | \-m, \--makeglossary | Generates a glossary of proper names *before* translation to prevent errors. |

| **Debug** | \--debug | Saves raw LLM prompts and responses to a ./debug/ folder. |

## **🚀 Common Workflows**

### **1\. The Standard Translation**

Uses the default provider (defined in uaist\_settings.toml) and default target language.

uaist "movies/Dune.Part.Two.srt"

### **2\. Changing the Provider**

You can switch between different AI models by using the Nicks you defined in your settings.

\# Use the 'groq' profile (Llama 3\)  
uaist "movie.srt" \-w groq

\# Use the 'gemini-backup' profile  
uaist "movie.srt" \-w gemini-backup

### **3\. Translation with Glossary (Recommended for Fiction)**

For Sci-Fi, Fantasy, or Anime, proper nouns (names, places) are often mistranslated. The \-m flag fixes this by scanning the file first.

uaist "Frieren.srt" \-m \-l hun

**What happens:**

1. **Analysis:** The AI scans the *entire* subtitle file to extract names (e.g., "Frieren", "Himmel", "Stark").  
2. **Generation:** Creates a Frieren.glossprompt file containing "Do not translate: ..." instructions.  
3. **Translation:** Automatically starts the translation, feeding that glossary into the prompt.

### **4\. Debugging & Transparency**

If a translation fails or produces gibberish, use the debug flag to see exactly what is being sent to the AI.

uaist "bad\_result.srt" \--debug

* **Check:** ./debug/batch\_0\_prompt.txt (Did we send the text correctly?)  
* **Check:** ./debug/batch\_0\_response.txt (Did the AI refuse to answer?)

## **🧠 Advanced Features**

### **Smart Resume**

If the translation crashes, your internet disconnects, or you hit Ctrl+C:

1. **Don't Panic:** Do not delete the .srt.cache.json file created next to your video.  
2. **Retry:** Run the **exact same command** again.  
3. **Resume:** The tool detects the cache and resumes from the last successful block (e.g., Block 450 of 1200).

### **Intelligent Filename Fixing**

The tool automatically detects the **Source Language** of the subtitles to fix the output filename.

* **Scenario:** You have a file named Movie.Ger.srt (German source).  
* **Command:** uaist Movie.Ger.srt \-l eng  
* **Result:** The tool detects the source is German, removes .Ger, and creates Movie.eng.srt (instead of Movie.Ger.eng.srt).  
* **Note:** This works for common bibliographic codes (ger, fre, chi, etc.).

### **Context Limits (Groq / Llama)**

If you see errors like "Context Window Exceeded" when using \-m (Glossary) with smaller models:

1. Open uaist\_settings.toml.  
2. Find your provider block (e.g., \[\[ApiConfigs\]\] for Groq).  
3. Add/Edit the limit: GlossaryContextLimit \= 100000 (approx 25k tokens).