Configuration Guideuaist is configured using TOML files located in the same directory as the executable.1. Global Settings (uaist_settings.toml)This is the main configuration file. It controls default behaviors and defines the AI provider profiles.Global FieldsFieldDescriptionDefault ExampleDefaultProviderNickThe provider profile to use if -w is not specified."gemini"DefaultTargetLanguageThe target language code if -l is not specified."hun"API Config Blocks ([[ApiConfigs]])You can define multiple provider profiles.FieldTypeDescriptionNicksList<String>A list of identifiers for this profile (e.g., ["gemini", "gemini-1"]).ProviderStringThe API logic to use. Supported: "Gemini", "Groq", "OpenAI".EndpointStringThe full HTTP API URL.ModelStringThe model name parameter sent to the API.BatchSizeIntegerNumber of subtitle blocks to send in one request.WindowOverlapIntegerNumber of previous blocks to include for context.RateLimitDelayIntegerMilliseconds to wait between requests (to avoid 429 errors).GlossaryContextLimitInteger(Optional) Max characters to read for glossary generation. Useful for low-context models.Example uaist_settings.tomlDefaultProviderNick = "gemini"
DefaultTargetLanguage = "hun"

# --- Google Gemini Profile ---
[[ApiConfigs]]
Nicks = ["gemini", "gemini-backup"]
Provider = "Gemini"
Endpoint = "[https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent](https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent)"
Model = "gemini-2.5-flash"
BatchSize = 200
WindowOverlap = 10
RateLimitDelay = 4000
GlossaryContextLimit = 1000000

# Prompts are defined using multi-line strings
TranslationPrompt = '''
You are a professional subtitler. Translate to {TargetLanguage}.
{GlossaryPrompt}
Output format: [[ID]] Translated Text
The first line should be the: [[99999999]] English name of the source language.
'''
MakeGlossaryPrompt = "Analyze the text and identify proper nouns..."

# --- Groq Profile ---
[[ApiConfigs]]
Nicks = ["groq"]
Provider = "Groq"
Endpoint = "[https://api.groq.com/openai/v1/chat/completions](https://api.groq.com/openai/v1/chat/completions)"
Model = "llama-3.3-70b-versatile"
BatchSize = 40
WindowOverlap = 4
RateLimitDelay = 500
GlossaryContextLimit = 200000
2. API Keys (uaist_api_keys.toml)This file maps your Nicks to your secret API Keys.Security Warning: Never share or commit this file to version control.# Map nicks to keys
gemini        = "AIzaSy_YOUR_GOOGLE_KEY"
gemini-backup = "AIzaSy_YOUR_BACKUP_KEY"
groq          = "gsk_YOUR_GROQ_KEY"
3. Custom Languages (uaist_custom_languages.toml)(Optional) This file allows you to map short codes to full language names for the file renaming feature.Format: code = "Full Name" (Case-insensitive)kln  = "Klingon"
magy = "Magyar"
srb  = "Serbian"
