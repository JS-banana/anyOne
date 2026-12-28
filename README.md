# anyOne

**Any Agent, One Window.** A native macOS workspace for Claude Code, Codex, Antigravity CLI (agy), pi, and plain shells, organized by project.

**English** · [中文](README.zh.md)

> anyOne is under active development. Features and UI will keep changing.

## Highlights

- **Native terminal.** Press ⌘T for a login shell in your project or ⇧⌘N to choose an agent, model, and reasoning level. Agents run their own interface in a Metal terminal.
- **Launch presets.** anyOne stores presets locally and leaves your CLI settings and project files alone.
- **Session status.** anyOne uses terminal protocols, process events, and read-only transcripts without reading your screen. You handle approval prompts in the CLI.
- **Quitting and closing.** Quit with ⌘Q and the daemon keeps sessions running. Reopen the app to reconnect. To end a session, press ⌘W and confirm. Use ⌘Y to see history. Reopening an ended shell starts a new process in its original directory.

## Install

Requires an Apple Silicon Mac with macOS 14 or later. Download the DMG from [Releases](https://github.com/JS-banana/anyOne/releases/latest) and drag anyOne into Applications. Builds aren't notarized by Apple; if macOS blocks the first launch, see [Apple's guide](https://support.apple.com/en-us/102445). Checksums and updates: [Install & Release](docs/releasing.md) (in Chinese).

> Fresh installs from this source keep agy's permission prompts. Upgrades preserve existing presets. If you used an earlier version, check agy in **Settings → Launch Presets (设置 → 启动预设)** and remove `--dangerously-skip-permissions` to keep prompts enabled.

To build from source, see [Contributing](CONTRIBUTING.md) (in Chinese).

## Docs

Project docs are in Simplified Chinese: [Product Direction](docs/01-product-vision.md) · [Architecture](docs/03-architecture-spec.md) · [Changelog](CHANGELOG.md) · [Agent Guidelines](AGENTS.md)

## License

Copyright (c) 2026 anyOne contributors. The project as a whole is licensed under [AGPL-3.0-only](LICENSE). Previously MIT-licensed versions retain their MIT terms. Third-party materials retain their respective licenses; see [licensing and source information](docs/licensing.md).
