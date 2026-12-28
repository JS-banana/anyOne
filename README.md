# anyOne

**Any Agent, One Window.** A native macOS workspace for Claude Code, Codex, Antigravity CLI (agy), pi, and plain shells, organized by project.

**English** · [中文](README.zh.md)

> anyOne is under active development. Features and UI will keep changing.

## Highlights

- **Native terminal.** Agents run in their own interface inside a Metal terminal. No WebView, no replacement chat UI.
- **No config changes.** Never writes to `~/.claude`, `~/.codex`, `~/.gemini`, `~/.pi`, or your repositories. Launch presets live inside anyOne.
- **Hosts, doesn't orchestrate.** Session status comes from terminal protocols, process events, and read-only transcripts. anyOne doesn't read the screen or answer approval prompts for you.
- **Sessions survive quitting.** A background daemon keeps sessions running; reopen the app to reconnect.

## Install

Requires an Apple Silicon Mac with macOS 14 or later. Download the DMG from [Releases](https://github.com/JS-banana/anyOne/releases/latest) and drag anyOne into Applications. Builds aren't notarized by Apple; if macOS blocks the first launch, see [Apple's guide](https://support.apple.com/en-us/102445). Checksums and updates: [Install & Release](docs/releasing.md) (in Chinese).

> The built-in agy preset includes `--dangerously-skip-permissions`. To keep permission prompts, remove it in **Settings → Launch Presets** first.

To build from source, see [Contributing](CONTRIBUTING.md) (in Chinese).

## Docs

Project docs are in Simplified Chinese: [Product Direction](docs/01-product-vision.md) · [Architecture](docs/03-architecture-spec.md) · [Changelog](CHANGELOG.md) · [Agent Guidelines](AGENTS.md)

## License

Copyright (c) 2026 anyOne contributors. The project as a whole is licensed under [AGPL-3.0-only](LICENSE). Previously MIT-licensed versions retain their MIT terms. Third-party materials retain their respective licenses; see [licensing and source information](docs/licensing.md).
