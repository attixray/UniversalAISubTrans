@echo off
setlocal
set APP_NAME=uaist
set DIST_DIR=dist

echo ========================================
echo   Building %APP_NAME% for Release
echo ========================================

:: 1. Run Tests (Spec 4 & 6)
echo [1/4] Running unit tests...
cargo test --release
if %errorlevel% neq 0 (
    echo.
    echo [ERROR] Tests failed! Build aborted.
    exit /b %errorlevel%
)

:: 2. Build Release Binary
echo [2/4] Compiling release binary...
cargo build --release
if %errorlevel% neq 0 (
    echo.
    echo [ERROR] Build failed!
    exit /b %errorlevel%
)

:: 3. Prepare Distribution Folder (Spec 3.1)
echo [3/4] Organizing distribution files...
if not exist %DIST_DIR% mkdir %DIST_DIR%

copy /y "target\release\%APP_NAME%.exe" "%DIST_DIR%\"
if exist "uaist_settings.toml" copy /y "uaist_settings.toml" "%DIST_DIR%\"
if exist "uaist_custom_languages.toml" copy /y "uaist_custom_languages.toml" "%DIST_DIR%\"
if exist "uaist_api_keys.SAMPLE.toml" copy /y "uaist_api_keys.SAMPLE.toml" "%DIST_DIR%\"

:: Note: We don't copy uaist_api_keys.toml by default to prevent 
:: accidental leakage of private keys if you share the dist folder.

:: 4. Cleanup
echo [4/4] Done!
echo.
echo Binary and config files are located in the \%DIST_DIR% folder.
echo ========================================
pause