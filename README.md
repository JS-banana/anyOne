<div align="center">
  <img src="apps/macos/Sources/AnyOneApp/Marks.xcassets/AnyOneMark.imageset/anyOne.svg" width="76" height="76" alt="anyOne app icon">
  <h1>anyOne</h1>
  <p><strong>Any Agent, One Window.</strong></p>
  <p>
    A native macOS workspace for Claude Code, Codex, Antigravity CLI (agy), pi, and plain shells—organized by project, without touching your CLI configs.
  </p>
  <p>
    <a href="https://github.com/JS-banana/anyOne/releases/latest"><strong>Download for macOS</strong></a>
    ·
    <a href="CHANGELOG.md">Changelog</a>
    ·
    <strong>English</strong>
    ·
    <a href="README.zh.md">中文</a>
  </p>
</div>

![anyOne workspace showing multiple agent sessions under one project, live sidebar status, and a Codex sub-call timeline](docs/assets/workspace.png)

<p align="center"><sub>Captured from the native app using built-in sample data. The current interface is in Simplified Chinese.</sub></p>

## Why anyOne

- **Use the CLI’s own interface.** Run agents and login shells in a Metal-accelerated terminal built with Swift, Rust, and `libghostty-vt`. It supports CJK input methods and pasting images from the clipboard, without a WebView or a replacement chat interface.
- **Zero config mutation.** Never writes to `~/.claude`, `~/.codex`, `~/.gemini`, `~/.pi`, or files in your repositories. Reusable launch presets—agent, model, thinking level, extra flags, and environment variables—live inside anyOne.
- **Host, don't orchestrate.** Tracks live session states (running, waiting for input, ready, exited) through terminal protocol handshakes (`OSC 7501`), process lifecycle, and read-only transcripts—never screen-scraping, synthetic keystrokes, or intercepted approval prompts.
- **One project, multiple worktrees.** Sessions from linked Git worktrees appear under the same project in the sidebar. The branch and change summary refer to the project root. anyOne doesn’t merge branches or modify your working trees.
- **Quit without ending sessions.** The background daemon (`anyoned`) keeps live sessions running when you quit. Reopen anyOne to reconnect. Closing an individual session instead moves it to history, with a warning if work is still running.
- **Quotas and sub-calls.** See remaining subscription quotas when the CLI reports them, without extra account polling. Token, cost, CPU, and memory readouts are optional. When one agent calls another (for example, Claude running `codex exec`), the sidebar groups detected calls under the parent session. Open a call for available logs and, when verified, a Codex or agy turn timeline.

## Getting Started

Requires **macOS 14 (Sonoma) or later** on **Apple Silicon**. You can use a shell without installing an agent. To run an agent, install its CLI separately.

Download the latest DMG (`anyOne-*-macos-arm64.dmg`) from [GitHub Releases](https://github.com/JS-banana/anyOne/releases/latest), drag **anyOne** into **Applications**, and open it from there. Release builds are ad-hoc signed rather than Apple-notarized—verify `SHA256SUMS` before opening, and see [Apple's guide to opening apps safely](https://support.apple.com/en-us/102445) if macOS prompts on first launch.

Automatic update checks are off by default. Check manually or opt in from the **anyOne** menu or **Settings → About (设置 → 关于)**; anyOne always asks before installing and restarting ([Install & Updates](docs/releasing.md#安装与更新), in Chinese).

Once open:

1. **Add a project** by dropping a folder onto the sidebar or pressing `⇧⌘O`.
2. **Start a session** with `⌘N` (default preset), `⇧⌘N` (choose agent, model, and thinking level), or `⌘T` (plain shell). Edit reusable presets in **Settings (设置)** (`⌘,`).
3. **Switch and reopen sessions.** Press `⇧⌘J` to jump to an active session, prioritizing requests for input. Close with `⌘W`, browse history with `⌘Y`, or reopen the last closed session with `⇧⌘T`. Press `⌘/` for shortcuts.

When an agent launched directly from anyOne exits and its background tasks finish, press **Return** on the exit screen to continue. The CLI resumes the conversation if it has a recovery record. Otherwise, it starts a new conversation with the original preset. Reopening a plain shell starts a new shell in its launch directory.

Prefer building from source? See [Toolchain & Build](CONTRIBUTING.md#2-工具链与格式) *(in Chinese)*—requires Rust and Xcode 27+ with the Metal toolchain.

## Documentation

*Project documentation is currently maintained in Simplified Chinese.*

- **Releases & Updates:** [Changelog](CHANGELOG.md) · [Install, Verification & Release Guide](docs/releasing.md)
- **Product & Planning:** [Product Vision](docs/01-product-vision.md) · [Roadmap](docs/04-roadmap.md) · [Open Decisions](docs/05-open-decisions.md)
- **Architecture & ADRs:** [Architecture Spec](docs/03-architecture-spec.md) · [Native Terminal & CLI Delegation (ADR-0005)](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) · [Swift Shell, Rust Core & PTY Host (ADR-0006)](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)
- **Research & Contributing:** [Terminal Landscape](docs/research/terminal-landscape.md) · [Agent CLI Invocation Playbook](docs/research/agent-cli-invocation-playbook.md) · [Design Reviews](docs/research/consults/) · [Contributing](CONTRIBUTING.md) · [Agent Guidelines](AGENTS.md)

## License

[MIT](LICENSE)
