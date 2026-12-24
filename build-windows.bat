@echo off
rem ---------------------------------------------------------------------------
rem  explorer - native Windows build (x86_64-pc-windows-gnu)
rem
rem  Thin wrapper around build-windows.ps1 (same folder). Everything - the
rem  portable Rust toolchain, cargo registry/git cache, target dir, iced and
rem  softbuffer overlays, dlltool, MinGit/WinLibs fallbacks - lives under
rem  %TEMP%\explorer-rs-build (override: set EXPLORER_TMPROOT=D:\somewhere).
rem  No rustup, nothing installed, nothing written to %USERPROFILE%.
rem
rem  Usage:
rem    build-windows.bat               build (release) -> dist\windows
rem    build-windows.bat run [args]    build + run in this console, log to dist\windows\explorer-run.log
rem    build-windows.bat debug [args]  debug build (symbols, backtraces) + run, log to dist\windows\explorer-debug.log
rem    build-windows.bat selftest      hello-world with a raw-dylib import, same toolchain (diagnosis)
rem    build-windows.bat check         cargo check
rem    build-windows.bat test          cargo test
rem    build-windows.bat dist          same as build
rem    build-windows.bat clean         delete the target dir only
rem    build-windows.bat clean-all     delete the whole %TEMP% build root
rem    build-windows.bat env           print the environment and open a shell
rem
rem  Options (environment variables):
rem    FEATURES=wgpu            cargo features (same meaning as in Makefile)
rem    EXPLORER_TMPROOT=path    build root instead of %TEMP%\explorer-rs-build
rem    RUST_UPDATE=0            reuse the cached toolchain, skip "latest" check
rem    DLLTOOL=llvm             use llvm-dlltool instead of GNU dlltool (default)
rem ---------------------------------------------------------------------------
setlocal
powershell -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-windows.ps1" %*
set "RC=%ERRORLEVEL%"
if not "%RC%"=="0" (
    echo.
    echo ==^> FAILED with exit code %RC%
    if "%EXPLORER_NOPAUSE%"=="" pause
)
endlocal & exit /b %RC%
