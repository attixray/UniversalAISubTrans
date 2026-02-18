# **Software Specification: Universal AI Subtitle Translator (v3.3)**

## **1\. Project Overview**

* **Name:** Universal AI Subtitle Translator (uaist)  
* **Goal:** A high-performance Rust-based CLI tool to translate SRT files using LLMs.  
* **Key Value:** Ensures conversational continuity through a sliding window context, provides high reliability through smart partial-batch recovery, and maintains a responsive UI.

## **2\. Technical Requirements**

* **Language:** Rust (Stable)  
* **Target OS:** Windows 10/11 (x64)  
* **External Crates:** tokio (async), reqwest (API), serde (JSON), regex (parsing), indicatif (progress), clap (CLI), isolang (language codes).

## **3\. Configuration & Data Models**

### **3.1. File Structure**

The executable reads from its own directory (env::current\_exe() parent):

1. **uaist\_settings.toml**: Global settings and provider-specific configurations.  
2. **uaist\_api\_keys.toml** (Optional): A simple key-value pair file mapping provider "Nicks" to secret keys. Merged into the main config at runtime.  
3. **uaist\_custom\_languages.toml** (Optional): Custom language name resolving table.   
   The lookup is case-insensitive.  
   e.g.:  
   kln \= "Klingon"  
   magy \= "Magyar"

### **3.2. Input file appendix**

If there is a file with ".glossprompt" extension beside the input file (c:\\movies\\movie.srt \+ c:\\movies\\movie.glossprompt) it must be used as {GlossaryPrompt} (See the TranslationPrompt later)

This file contains the complete additional system instructions (LLM prompt) together with the glossary itself. (Eg.: “\\nDo not translate the following names to the target language\! Glossary: Sephan; Frieren; Annabel\\n”)

### 

### **3.3. Configuration Data Models**

The application uses TOML for configuration to support comments and cleaner multi-line strings.

* **AppConfig**:  
  * DefaultProviderNick: String (e.g., "gemini").  
  * DefaultTargetLanguage: ISO code (e.g., "hun").  
  * ApiConfigs: List of ApiConfig objects.  
* **ApiConfig** (Per-Provider Settings):  
  * Nicks (List\<String\>): A list of identifiers (e.g., `["gemini", "gemini-backup"]`) that share this configuration profile.  
  * Provider \<string\>: This field determines **which API standard** to use (Gemini/Groq/OpenAI).  
  * Model \<string\>: This field tells the API **which AI model** to load on their servers.  
  * Endpoint \<string\>: URL to API end point  
  * BatchSize \<integer\>: (Number of *new* blocks to translate per request.)  
  * WindowOverlap (Optional\<integer\>): (Number of *previous* blocks sent as context (specific to the model's capability)).  
  * MakeGlossaryPrompt (Optional\<string\>): A prompt template used when the \-m flag is active. It should instruct the LLM to extract names/terms and forbid their translation.  
  * TranslationPrompt \<string\>: System instructions.  
    Must include an instruction to identify the source language using ID \[\[99999999\]\].  
    The “{TargetLanguage}” text(s) in this prompt will be replaced with the fully resolved target language name.  
    The “{GlossaryPrompt}” text in this prompt will be replaced with the content of the optional corresponding .glossprompt file  
  * RateLimitDelay (Optional\<Integer\>): Milliseconds to wait between batches.  
  * GlossaryContextLimit (Optional\<Integer\>):  A character limit for the text extraction phase of glossary generation. If the input text exceeds this limit, it will be truncated to prevent LLM context errors (useful for models with smaller windows like Llama/Groq).  
* **ApiKeys**:  
  * keys: HashMap\<String, String\> mapping Nick \-\> Secret Key.

## **4\. Core Logic & Features**

### **4.1. The Sliding Window Context**

To maintain conversational flow, the app uses a dynamic sliding window:

* The request sends \[Overlap Blocks\] \+ \[BatchSize New Blocks\].  
* The Overlap count is defined per-provider in uaist\_settings.json (e.g., Gemini uses 10, Llama uses 4).  
* The Prompt does *not* use explicit "Context" headers; it presents a continuous list of blocks to the LLM.

### **4.2. Delimiter & Parsing**

* **ID Format:** All block IDs in prompts are wrapped in double brackets: \[\[123\]\]. This prevents confusion with hashtags or numbers in the text.  
* **Text Preservation:** The parser in srt.rs uses a line-based approach (splitting by \\n\\n) to preserve multiline subtitles and handle mixed line endings (\\r\\n) without data loss.

### **4.3. Smart Partial-Batch Recovery**

If the LLM response is incomplete (e.g., skips a block or stops early):

1. The app iterates through the expected IDs.  
2. As soon as a gap is found (e.g., 10, 11, \[MISSING\], 13), the batch processing stops.  
3. Valid blocks (10, 11\) are saved.  
4. The current\_index is updated to the first missing block (12).  
5. The next loop iteration retries starting exactly from block 12  
   (Plus of course sends some previous ids too if WindowOverlap \> 0).

### **4.4. UI & Progress**

* **Continuous Feedback:** The progress bar uses enable\_steady\_tick, ensuring the elapsed time clock continues to run even while the app is await-ing an API response.  
* **Debug Mode:** Using \--debug creates a ./debug/ folder saving batch\_X\_prompt.txt and batch\_X\_response.txt for inspection.

## **5\. Application Workflow**

### **5.1. Progressive Initialization**

To ensure a responsive user experience, the application must print status information immediately as it becomes available:

1. Print Application Name/Version.  
2. Parse Args \-\> Print Input Filename and Target Language.  
   (Print helpful error messages on error \-\> stop)  
3. Load Config (uaist\_settings.json)  
   (Print helpful error messages on error \-\> stop)  
4. If uaist\_api\_keys.json exists, merge keys matching the Nick.  
5. Print Provider Name/Model.  
6. Print helpful error messages if the api key is still missing (or the default dummy) \-\> stop  
7. Parse SRT \-\> Print block count.  
8. Load .srt.cache.json if it exists to resume.

### **5.2. Glossary Generation (if \-m is used)**

1. Extract **only the text content** from all subtitle blocks (strip IDs and Timestamps to save context window tokens).  
2. **Safety Check:** If `GlossaryContextLimit` is defined in the provider settings, check the total character count. If it exceeds the limit, truncate the text and log a warning to the console.  
3. Send the (potentially truncated) text to the LLM using `MakeGlossaryPrompt`, injecting `{TargetLanguage}` into the system prompt template.  
4. Save the response to \[filename\].glossprompt. Note: If this file already exists, the \-m flag forces it to be overwritten.  
5. Proceed immediately to translation using this new file.

### **5.3. Translation Loop (The "Main Loop")**

Iterate through the SRT blocks using the sliding window strategy.

1. **Prepare Context:** Combine previous blocks (Overlap) \+ new blocks (Batch).  
2. **Construct Prompt:** Inject {TargetLanguage} and {GlossaryPrompt} content.  
3. **Debug Save (Pre-flight):** If \--debug is on, save the batch\_X\_prompt.txt **before** the API call to capture data in case of a crash.  
4. **API Call:** Send request to LLM.  
5. **Debug Save (Post-flight):** Save batch\_X\_response.txt.  
6. **Parse Response:**  
   * Extract text for standard IDs (e.g., \[\[1\]\]).  
   * **Source Detection:** Check for ID \[\[99999999\]\]. If found, increment a "vote" counter for the detected language name by the current Batch Size (as weight).  
7. **Smart Recovery:** Match returned IDs to expected IDs. If a gap is found, stop the batch at the gap and retry the remaining blocks in the next iteration.  
8. **Update UI:**  
9. Display dynamic range: \[ Current..EndBatch / Total \].  
10. Save progress to \[filename\].srt.cache.json.  
11. Wait RateLimitDelay.

## **6\. Output & Post-Processing**

### **6.1. Intelligent Filename Generation**

Instead of simply appending the target language code, the application must attempt to **replace** the source language code in the filename.

**Logic:**

* Determine the **Winner Source Language** based on the highest votes collected via \[\[99999999\]\].  
* Resolve the Winner Name (e.g., "German") to a list of possible codes:  
  * **Name:** german  
  * **ISO 639-1:** de  
  * **ISO 639-3 (Technical):** deu  
  * To support common subtitle conventions that **differ from ISO standards**, some explicit mapping is required for: ger, fre, chi, dut, rum, gre, spa, ita, jpn, rus, eng.  
* **Scan Filename:** Check if the input filename ends with any of these codes (case-insensitive).  
  * *Match:* Remove the source suffix and append the target suffix.  
    * movie.ger.srt \-\> movie.hun.srt  
  * *No Match:* Fallback to append mode.  
    * movie.srt \-\> movie.hun.srt

  (The system preserves the casing of the original file extension (e.g., `.sRt` remains `.sRt`)

example:

1. **Input:** MoViE.Ger.sRt (Target: hun)  
2. **Detection:** LLM votes 95% for "German".  
3. **Lookup:** "German" maps to \[german, de, deu, ger\].  
4. **Split:** Cut and store the original extension \[.sRt\] \-\> MoViE.Ger  
5. **Scan:** Does MoViE.Ger end with .german? No. .de? No. .ger? **YES**.  
6. **Action:**   
   1. Cut Ger \-\> MoViE  
   2. Append .hun \-\> MoViE.hun  
   3. Append the original extension: .sRt \-\> MoViE.hun.sRt  
7. **Result:** MoViE.hun.sRt.

### **6.2. Cleanup**

* Save the final .srt file.  
  If the target filename already exists, the application automatically appends a counter (e.g., `movie.hun(2).srt`) to prevent overwriting.  
* Delete the .srt.cache.json file.  
* Print the detected source language and the final output path.

## **7\. CLI Usage**

uaist.exe \<INPUT\_FILE\_PATH\> \[-w \<PROVIDER\_NICK\>\] \[-l \<TARGET\_LANGUAGE\>\] \[--debug\]

### **7.1. CLI Arguments**

If no parameter is provided at all print a help.  
The following arguments are supported:

| Argument | Short | Long | Description |
| :---- | :---- | :---- | :---- |
| **Input File** | (Positional) |  | Path to the source .srt file. |
| **Provider** | \-w | \--with | Override default provider Nick (e.g., gemini, groq).(Searches against the `Nicks` list ) |
| **Language** | \-l | \--lang | Override default target language code (e.g., hun, spa). First try to resolve the full language name by using the uaist\_custom\_languages.txt Then try to resolve via ISO 639-2 or ISO 639-1 (e.g., hu or hun \-\> Hungarian)  (use isolang crate)if not successful use the given language name without decoding it as {TargetLanguage} in the prompt. |
| **Glossary** | \-m | \--makeglossary | Generates a .glossprompt file using the LLM before translation starts.Saves the result beside the input file. And then starts the translation using the just made glossary prompt. |
| **Debug** |  | \--debug | Saves raw prompts/responses to ./debug/. |

## **8\. Testing Requirements**

Codebase includes \#\[cfg(test)\] modules covering:

* **SRT Parsing:** Handling of multiline text and \\r\\n.  
* **LLM Response:** Correct extraction of \[\[ID\]\] text containing special characters (\#, numbers).  
* **Config Merging:** Correct overriding of API keys.

## 

## **9\. Setting example (with API parameters)**

While coding make sure that the API you are using is still exist (not obsolete)

### **uaist\_settings.toml `example`:**

DefaultProviderNick \= "gemini"  
DefaultTargetLanguage \= "hun"

\# \--- Provider 1: Gemini \---  
\[\[ApiConfigs\]\]  
Nicks \= \["gemini", "gemini1"\]  
Provider \= "Gemini"  
Endpoint \= "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent"  
Model \= "gemini-2.5-flash"  
BatchSize \= 200  
WindowOverlap \= 10  
RateLimitDelay \= 7000

\# You can use standard python-style multi-line strings\!  
MakeGlossaryPrompt \= '''  
You are a professional subtitle translator.  
Your native language is {TargetLanguage}.  
Analyze the following subtitle text.   
Identify proper nouns (persons, characters) that you consider inappropriate for translation into {TargetLanguage}.  
Return a system instruction that strictly forbids translating these terms (and nothing else).  
Format:  
DO NOT TRANSLATE THE FOLLOWING TERMS: Term1, Term2, Term3.  
'''  
              
TranslationPrompt \= '''  
You are a professional subtitler.  
Translate the following subtitles to {TargetLanguage}.  
{GlossaryPrompt}  
Output format: \[\[ID\]\] Translated Text.  
Multiline texts can be translated and returned in multiple lines accordingly.  
The first line should be the: \[\[99999999\]\] LANGUAGE (the English name of the SOURCE (not the target\!) language) (e.g.: \[\[99999999\]\] Korean)  
'''

\# \--- Provider 2: Groq \---  
\[\[ApiConfigs\]\]  
Nicks \= \["groq"\]  
Provider \= "Groq"  
Endpoint \= "https://api.groq.com/openai/v1/chat/completions"  
Model \= "llama-3.3-70b-versatile"  
BatchSize \= 40  
WindowOverlap \= 4  
RateLimitDelay \= 500  
GlossaryContextLimit \= 200000 \# Limit to 200,000 characters (approx 50k tokens) to be safe

MakeGlossaryPrompt \= '''  
You are a professional subtitle translator.  
Your native language is {TargetLanguage}.  
Analyze the following subtitle text.  
Identify proper nouns (persons, characters) that you consider inappropriate for translation into {TargetLanguage}.  
Return a system instruction that strictly forbids translating these terms (and nothing else).  
Format:  
DO NOT TRANSLATE THE FOLLOWING TERMS: Term1, Term2, Term3.  
'''  
TranslationPrompt \= '''  
You are a professional subtitler.  
Translate the following subtitles to {TargetLanguage}.  
{GlossaryPrompt}\\nOutput format: \[\[ID\]\] Translated Text.  
IMPORTANT: start your answer with \[\[99999999\]\] LANGUAGE (the English name of the SOURCE (not the target\!) language) (e.g.: '\[\[99999999\]\] Korean')  
Then continue with the translated output (\[\[ID\]\] Translated Text). Do NOT add anything else\!  
'''

### **`uaist_api_keys.toml example`:**

\# Get your free API key here: https://aistudio.google.com/app/apikey  
gemini   \= "YOUR\_GEMINI\_KEY\_HERE"  
gemini1 \= "YOUR\_BACKUP\_KEY\_HERE"  
\# Get your API key here: https://console.groq.com/keys  
groq     \= "YOUR\_GROQ\_KEY\_HERE"

### **`uaist_custom_languages.toml example`:**

\# Custom mappings (Code \= "Full Name")  
kln \= "Klingon"  
magy \= "Magyar"  
srb \= "Serbian"