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

- **Real native TUIs, native macOS speed.** Runs Claude Code, Codex, Antigravity CLI (agy), pi, and standard login shells directly inside a Metal-accelerated terminal built with Swift, Rust, and `libghostty-vt`—no WebView and no custom chat wrapper. New CLI capabilities work on day one, with reliable CJK/IME input and clipboard image paste.
- **Zero config mutation.** Never writes to `~/.claude`, `~/.codex`, `~/.gemini`, `~/.pi`, or files in your repositories. Reusable launch presets—agent, model, thinking level, extra flags, and environment variables—live inside anyOne.
- **Host, don't orchestrate.** Tracks live session states (running, waiting for input, ready, exited) through terminal protocol handshakes (`OSC 7501`), process lifecycle, and read-only transcripts—never screen-scraping, synthetic keystrokes, or intercepted approval prompts.
- **Organized by project and worktree.** Groups sessions by project and automatically merges Git worktrees belonging to the same repository, alongside branch and diff summaries. The sidebar surfaces active and waiting sessions so you can jump straight to whichever agent needs you.
- **Sessions outlive the window.** A lightweight background daemon (`anyoned`) keeps live PTYs running when you quit the app; reopen anyOne to pick up right where you left off. Exited agents can resume with the original CLI from the exit view (or auto-archive once background tasks finish), and closing a session warns about active work before moving it to history.
- **Local-only quotas and sub-call visibility.** Displays remaining subscription quotas in the title bar from each CLI's existing local records—no extra account polling—plus optional token, cost, and system CPU/memory readouts. When one agent spawns another (such as Claude running `codex exec`), anyOne nests the sub-call under its parent session with readable logs and turn timelines (Codex and agy), while leaving delegation and context entirely to the CLIs.

## Getting Started

Requires **macOS 14 (Sonoma) or later** on **Apple Silicon**, along with whichever agent CLIs you already use.

Download the latest DMG (`anyOne-*-macos-arm64.dmg`) from [GitHub Releases](https://github.com/JS-banana/anyOne/releases/latest), drag **anyOne** into **Applications**, and open it from there. Release builds are ad-hoc signed rather than Apple-notarized—verify `SHA256SUMS` before opening, and see [Apple's guide to opening apps safely](https://support.apple.com/en-us/102445) if macOS prompts on first launch.

Automatic update checks are off by default. Check manually or opt in from the **anyOne** menu or **Settings → About (设置 → 关于)**; anyOne always asks before installing and restarting ([Install & Updates](docs/releasing.md#安装与更新), in Chinese).

Once open:

1. **Add a project** by dropping a folder onto the sidebar or pressing `⇧⌘O`.
2. **Start a session** with `⌘N` (default preset), `⇧⌘N` (choose agent, model, and thinking level), or `⌘T` (plain shell). Edit reusable presets in **Settings (设置)** (`⌘,`).
3. **Stay in flow** by jumping to waiting sessions with `⇧⌘J`, closing with `⌘W`, or reopening from history with `⌘Y` / `⇧⌘T`. Press `⌘/` anytime for all shortcuts.

Prefer building from source? See [Toolchain & Build](CONTRIBUTING.md#2-工具链与格式) *(in Chinese)*—requires Rust and Xcode 27+ with the Metal toolchain.

## Documentation

*Project documentation is currently maintained in Simplified Chinese.*

- **Releases & Updates:** [Changelog](CHANGELOG.md) · [Install, Verification & Release Guide](docs/releasing.md)
- **Product & Planning:** [Product Vision](docs/01-product-vision.md) · [Roadmap](docs/04-roadmap.md) · [Open Decisions](docs/05-open-decisions.md)
- **Architecture & ADRs:** [Architecture Spec](docs/03-architecture-spec.md) · [Native Terminal & CLI Delegation (ADR-0005)](docs/adr/0005-native-terminal-host-and-cli-native-delegation.md) · [Swift Shell, Rust Core & PTY Host (ADR-0006)](docs/adr/0006-swift-shell-rust-core-and-pty-host.md)
- **Research & Contributing:** [Terminal Landscape](docs/research/terminal-landscape.md) · [Agent CLI Invocation Playbook](docs/research/agent-cli-invocation-playbook.md) · [Design Reviews](docs/research/consults/) · [Contributing](CONTRIBUTING.md) · [Agent Guidelines](AGENTS.md)

## License

[MIT](LICENSE)
