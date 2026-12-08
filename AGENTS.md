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

## 修改范围

- 只做我明确要求的改动，改动尽量小。
- 不要顺手优化、重构，或修改我没提到的界面、图标、文案和功能。
- 如果认为其他地方也该改，只在回复里提出，等我同意再改。
- 需求有多种理解或做法时，先问我。
- 完成后列出改过的文件和改动内容。
