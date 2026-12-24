<div align="center">
  <img src="public/favicon.png" alt="MuseCanvas Logo" width="84" />
  <h1>MuseCanvas</h1>
  <p><strong>Make things with AI, not just chat. A local-first desktop workspace where every output is an artifact: previewable, editable, versioned. Built with Tauri 2, React, and Rust.</strong></p>
  <p>Built with Tauri 2, React 19, TypeScript, and Rust.</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <a href="./README.en.md">English</a>
  </p>
  <p>
    <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8D8?style=flat-square" />
    <img alt="React 19" src="https://img.shields.io/badge/React-19-61DAFB?style=flat-square" />
    <img alt="Rust 1.85+" src="https://img.shields.io/badge/Rust-1.85%2B-DEA584?style=flat-square" />
    <img alt="License: Apache-2.0" src="https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square" />
  </p>
</div>

---

## Overview

**MuseCanvas** is a local-first cross-platform desktop workspace for Windows, macOS, and Linux. Rather than treating AI output as ephemeral chat transcripts, MuseCanvas centers around **Artifacts** — standalone, live-previewable, editable, versioned, and safely exportable creations produced alongside your conversation.

All conversations, artifacts, local indexes, and settings remain on your machine with no cloud account requirement or forced cloud sync.

## Key Features

### 1. Split-Pane Canvas & Six Versioned Artifact Types

- **Focused Desktop Workbench**: Single-window split layout with Agent chat on the left and the Artifact canvas on the right. Empty conversations give chat the full width; the canvas opens automatically upon the first created artifact and remembers split width and open/closed state per conversation.
- **Six Built-In Artifact Types**:
  - `markdown`: Structured document preview and source editing.
  - `code`: Lightweight multi-language syntax highlighting with line numbers.
  - `html`: Origin-isolated preview served over a custom application protocol with a dedicated artifact CSP and `sandbox="allow-scripts"` (forbidding `allow-same-origin`, `allow-top-navigation`, `allow-popups`, `allow-forms`, and `allow-downloads`). Scripts and `https` assets work inside the sandbox without any access to app DOM, storage, or IPC.
  - `svg`: Sanitized static sandbox preview (`sandbox=""`, no script execution) with fit-to-window and zoom controls.
  - `chart`: Local on-demand Apache ECharts rendering supporting line, area, bar, stacked bar, pie/donut, scatter, radar, and heatmap charts plus data-table toggling.
  - `composition`: Constrained JSON composition pages powered by 21 built-in components and a static MuseCanvas icon allowlist, with no arbitrary JS or JSX execution.
- **Full Version History & Seamless Editing**:
  - Agent creations and updates automatically append versions; manual source/title edits auto-save after a 1.5s pause or immediately via `Ctrl/Cmd+S` with no-op deduplication and conflict protection.
  - Past versions stay read-only; restoring any version appends a new version preserving full lineage (`agent`/`user` provenance and SHA-256 hashes).
- **Safe Multi-Format Export**: Export raw files for all 6 types, **Safe Static Copies** for HTML/SVG (stripping scripts and external references), offline PDF export (native WebView2 on Windows / WKWebView on macOS), PNG export, and optional source attribution sidecars (`.sources.md` / `.sources.json`).

#### Imported Website Output (Artifact 2.0 · Partial Implementation)

- Choose **Import website output** in the artifact canvas, select a prebuilt `dist` with the native directory picker, review it, and confirm. Files and binary assets become an app-managed, read-only version independent of the original directory; updates require reimporting.
- Includes read-only file browsing, history references, backup, and project transfer. The runnable-site ZIP preserves scripts and requires an explicit risk acknowledgement; it is not a sanitized Safe Static Copy. Imports are limited to 2,000 files, 20 MiB per file, and 100 MiB total.
- **Runtime preview remains disabled in release builds pending native validation on all three platforms.** Strict offline mode also disables execution while keeping file browsing and export available. Browser development mode uses bundled example files only and never reads a local directory or executes the sample site. The current path baseline is relative base / hash routing, not root-relative assets or history fallback.
- Source-project compilation, dependency installation, project configuration/scripts, and HMR are not implemented. Imported output is not the original React source project.

### 2. Built-In Creative Agent Runtime & Controlled Tooling

- **Rust-Side Streaming Runtime**: Handles context assembly, multi-turn tool execution, streaming deltas, cooperative cancellation (`request_id -> CancellationToken`), and token usage tracking.
- **Structured Workflows & Personalization**: Includes agent-managed task progress, staged web research, project workspaces, attachments and local library search, long-term memory with smart proposals, and customizable style packs.
- **Web Search & Browsing**: Built-in `web.search` (multi-instance BYOK support for Tavily, Exa, and Brave Search), `web.fetch`, and headless platform WebView `web.browse`.
- **Isolated Local Python WASM Sandbox**: Runs code inside a fresh one-shot `musecanvas_pyworker` process backed by Wasmtime and bundled CPython 3.15.3 WASM — cleared environment (`.env_clear()`), OS process containment (Windows Job Object / Unix process group), strict memory/fuel/timeout/stdout/stderr caps, and zero WASI network or writable host filesystem capabilities. Never invokes host Python or a system shell.
- **MCP Client**: Built on `rmcp` supporting local `stdio` and remote `Streamable HTTP` servers; never auto-connects on launch.
- **Explicit Tool Approval Policies**: Per-conversation persisted approval modes — **Ask every time** (default), **Auto-allow** (built-in + connected MCP tools), or **Deny tools** — alongside an independent web search toggle.

### 3. Multi-Protocol Model Providers & OS Keyring Security

- **Four Standard Protocol Adapters**:
  - OpenAI Chat Completions (`/v1/chat/completions`)
  - OpenAI Responses (`/v1/responses`)
  - Anthropic Messages (`/v1/messages`)
  - Google Gemini (`generateContent` / `streamGenerateContent`)
- **13 Built-In Presets + Custom Endpoints**: OpenAI, Anthropic, Google Gemini, DeepSeek, Moonshot (Kimi), Zhipu AI (GLM), Qwen (DashScope), Volcengine Ark (Doubao), OpenRouter, SiliconFlow, Ollama, LM Studio, plus optional pluggable **ChatGPT / Codex OAuth (PKCE)** and arbitrary compatible custom endpoints with batch model discovery.
- **System Credential Storage**: API keys and OAuth tokens are stored exclusively via Rust `keyring` in **Windows Credential Manager**, **macOS Keychain**, or **Linux Secret Service** (GNOME Keyring / KWallet). Credentials are not intentionally copied to application tables or logs; diagnostics are redacted, while imported and user-authored content may still contain sensitive data.

### 4. Local-First Persistence & Verified Backups

- **SQLite + Disk Artifact Store**: Bundled SQLite (`rusqlite`) with forward-only migrations and enforced foreign keys; large artifact payloads are stored on disk with path and SHA-256 metadata.
- **Snapshot Backup & Isolated Restore**: Export full workspace snapshots and restore with isolated integrity validation and rollback safety.

## Architecture

```mermaid
flowchart LR
  UI["React 19 + TypeScript UI<br/>Chat / Artifact Canvas / Settings"] -- "Tauri IPC & Events" --> Cmd["Tauri Commands<br/>Validation & Orchestration"]
  Cmd --> Runtime["Rust Agent Runtime<br/>Streaming / Cancellation / Context"]
  Runtime --> Providers["Provider Adapters<br/>OpenAI Chat / Responses / Anthropic / Gemini"]
  Runtime --> Tools["Tool Registry & Approval Gate<br/>Artifacts / Web / Python WASM / MCP"]
  Cmd --> Repo["SQLite Repositories & Artifact Disk Store"]
  Cmd --> Keyring["OS Secure Storage<br/>Credential Manager / Keychain / Secret Service"]
  Tools --> PyWorker["musecanvas_pyworker<br/>Wasmtime + CPython WASM"]
```

### Repository Structure

```text
MuseCanvas/
├── src/                    # React 19 + TypeScript + Tailwind v4 frontend
│   ├── components/         # Shared UI primitives, desktop titlebar, brand & model icons
│   ├── features/           # chat / artifact / sidebar / settings / projects / library / sources / attachments
│   ├── lib/                # Typed Tauri IPC wrappers (api.ts), contracts (contract.ts), presets (presets.ts)
│   ├── state/              # Frontend state stores
│   └── styles/             # Design tokens and global styles (globals.css)
├── src-tauri/              # Tauri 2 + Rust backend
│   ├── migrations/         # Forward-only SQLite migrations
│   ├── resources/          # Bundled resources (CPython 3.15.3 WASM runtime)
│   └── src/
│       ├── commands/       # Tauri command handlers
│       ├── provider/       # Protocol adapters and model capability catalog
│       ├── runtime/        # Agent loop and streaming lifecycle
│       ├── tools/          # Tool registry, approval gate, and MCP client
│       ├── compute/        # Isolated local Python WASM compute supervisor
│       ├── repo/           # SQLite repositories
│       ├── export/         # Artifact export, safe static sanitization, offline PDF
│       ├── backup/         # Snapshot backup and validated restore
│       └── bin/            # Standalone musecanvas_pyworker binary
├── tests/                  # Frontend unit and UX invariant test suite
└── scripts/                # Design-token check and helper scripts
```

## Getting Started

### Prerequisites

- **Bun** `1.4.5+` (pinned frontend package manager)
- **Rust** `1.85+` (`edition = "2021"`)
- **Platform build prerequisites**:
  - **Windows**: Visual Studio C++ Build Tools + WebView2 Runtime
  - **macOS**: Xcode Command Line Tools
  - **Linux (Ubuntu 22.04+)**:
    ```bash
    sudo apt-get update && sudo apt-get install -y \
      libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev \
      librsvg2-dev patchelf xdg-utils
    ```

### Local Development

```bash
# 1. Install frontend dependencies
bun install

# 2. Build the local Python WASM sandbox worker (required to enable the built-in Python tool)
cargo build --manifest-path src-tauri/Cargo.toml --bin musecanvas_pyworker

# 3. Launch the desktop app in development mode (Vite on 127.0.0.1:1420 + Tauri shell)
bun run app:dev
```

### Verification & Build Commands

```bash
# Frontend checks and build
bun run check:tokens      # Verify design-token invariants
bun run typecheck         # Strict TypeScript type checking
bun test                  # Frontend unit and UX invariant tests
bun run build             # Production frontend bundle

# Rust checks and tests
cd src-tauri
cargo check --tests
cargo test --no-fail-fast

# Local desktop installer bundle
bun run app:build
# Builds/stages the Python sidecar for the same target/profile; Linux defaults to deb/AppImage.
# Sidecar only: bun run app:stage-worker --target x86_64-unknown-linux-gnu
```

### Multi-Platform Installers & Platform Notes

GitHub Actions CI and release workflows build installers for **Windows x64** (NSIS `.exe`), **macOS Apple Silicon & Intel** (`.dmg`), and **Linux x64** (`.deb` / `.AppImage`), bundling the isolated Python WASM sandbox and publishing `SHA256SUMS.txt`.

- Unsigned preview builds may require allowing the app in **System Settings → Privacy & Security** on macOS, or clicking **More info → Run anyway** in Windows SmartScreen.
- Offline Composition PDF export currently uses native WebView2 (Windows) and WKWebView (macOS); Linux offers a portable composition JSON export.

## Security & Privacy Boundaries

- **Local-First**: All conversations, artifacts, and settings stay local with no centralized account server.
- **Credential Isolation**: API keys and OAuth tokens are managed through OS secure storage. Diagnostics are redacted when created and persisted; review user-authored content before sharing logs, backups, or exports.
- **Untrusted Content Isolation**: HTML/SVG artifacts and model responses are treated as untrusted input. Previews enforce strict origin/sandbox isolation, and Safe Static exports strip scripts and external references.
- **Explicit Tool Authorization**: Tool execution is gated by explicit per-conversation policies and approvals; MCP servers never auto-connect at startup.
- **ChatGPT / Codex Login Notice**: Uses the Codex CLI OAuth PKCE flow rather than a public third-party API; it is implemented as an optional pluggable provider alongside standard API keys and local runtimes (Ollama / LM Studio).

## Attribution & License

- [Local SVG icons](src/components/icons/muse.tsx) use a 24 × 24 grid, 1.55-unit strokes, round caps and subtle corners. They support static and interactive states without external icon packages.
- Static SVG model and vendor icons are sourced unmodified from [`@lobehub/icons-static-svg`](https://github.com/lobehub/lobe-icons) (MIT License). All logos remain trademarks of their respective owners — see [src/assets/models/ATTRIBUTION.md](src/assets/models/ATTRIBUTION.md).
- Licensed under the [Apache License 2.0](LICENSE).
