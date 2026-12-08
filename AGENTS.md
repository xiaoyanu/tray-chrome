# Repository Guidelines

## Project Structure and Module Organization

TrayChrome is a Windows system-tray browser built with Rust, Tauri, and WebView2. The crate and packaging script live in `rust/`, the frontend lives in `rust/frontend/`, and `Resources/` contains the bundled icons.

## Build and Run

Use PowerShell on Windows with the prerequisites and commands in [the Rust guide](rust/README.md). Run `.\rust\pack.ps1` from the repository root to build the Windows x64 package.

## Coding Style and Naming

Format Rust code with `cargo fmt` and follow the surrounding code's conventions in the frontend.

## Testing

Run manual smoke tests on Windows after building. Verify the affected workflow, such as showing and hiding the window from the tray, switching tabs with keyboard shortcuts, or retaining settings after a restart. For startup failures, check the logs in the active data directory.

## Commits and Pull Requests

Recent commit subjects are short, often `update` with a feature or version. Prefer a concise subject that names the change. Describe the behavior change and verification steps in the pull request, link related issues when available, and include screenshots for visible UI changes.
