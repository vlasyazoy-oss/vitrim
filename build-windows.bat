@echo off
REM Сборка VITRUM на Windows. Нужны: Node.js, Rust (rustup) и Visual Studio Build Tools (C++).
where node >nul 2>nul || (echo Установите Node.js: https://nodejs.org & pause & exit /b 1)
where cargo >nul 2>nul || (echo Установите Rust: https://rustup.rs & pause & exit /b 1)
call npm install || (pause & exit /b 1)
call npx tauri build || (pause & exit /b 1)
echo.
echo Готово. Установщик: src-tauri\target\release\bundle\nsis\
explorer src-tauri\target\release\bundle\nsis
pause
