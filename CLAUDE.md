# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

NanoWhisper is a minimal desktop speech-to-text app built with **Tauri v2** (Rust backend + React/TypeScript frontend). It captures microphone audio, sends it to OpenAI Whisper API, and auto-pastes the transcribed text into the active application.

## Development Commands

```bash
# Run in development mode (starts Vite dev server + Tauri native app)
npm run tauri dev

# Production build
npm run tauri build

# Frontend only (Vite dev server on port 1420)
npm run dev

# Type-check + bundle frontend
npm run build
```

No tests or linting are configured.

## Architecture

### Two-Process Model (Tauri v2)

- **Rust backend** (`src-tauri/src/`): Audio capture, OpenAI API calls, SQLite history, keyboard simulation, system tray, global shortcuts
- **Web frontend** (`src/`): React UI for settings, history, and recording overlay

### Two-Window Design

- **Main window** (`src/App.tsx`): Settings, history list, onboarding. Hides on close (tray app pattern).
- **Overlay window** (`src/overlay/`): Decorationless, always-on-top waveform visualization. Created/destroyed dynamically per recording session.

### Backend Modules (`src-tauri/src/`)

| File | Responsibility |
|------|---------------|
| `lib.rs` | Core app logic: window management, shortcut registration, recording flow orchestration |
| `commands.rs` | Tauri IPC command handlers (bridge between frontend and backend) |
| `recorder.rs` | Audio recording via `cpal` on a dedicated thread, real-time RMS events |
| `transcribe.rs` | OpenAI transcription API client (multipart form upload) |
| `history.rs` | SQLite storage with `rusqlite_migration` |
| `settings.rs` | JSON settings persistence |
| `paste.rs` | Auto-paste via `enigo` keyboard simulation, macOS Accessibility FFI |

### Recording Flow

1. Native hotkey (default: Right Command on macOS / Right Control on Windows, solo tap) triggers `toggle_recording()`
2. **Start**: Creates overlay window → plays start sound → starts `cpal` audio stream → registers Escape for cancel
3. **Stop** (hotkey again): Unregisters Escape → stops recording → encodes WAV (16-bit mono) → calls OpenAI API → clipboard write → closes overlay → waits 350ms → simulate Cmd+V → save to SQLite history
4. **Cancel** (Escape): Stops recording, discards audio, closes overlay

### Data Storage

All persisted to `~/.nanowhisper/`:
- `settings.json` — API key, model, language, shortcut
- `history.db` — SQLite (table: `transcriptions`)
- `audio/` — WAV files (enables retry with different model/settings)

### Key Technical Decisions

- **Shortcut debounce**: 500ms debounce + `AtomicBool` CAS guard to prevent Tauri's known macOS double-fire bug
- **Transparent overlay**: Window uses `.transparent(true)` with semi-transparent background (`rgba(28, 28, 30, 0.92)`)
- **All windows created programmatically** — none defined in `tauri.conf.json`
- **enigo v0.6** wrapped in `Mutex<Enigo>` (`EnigoState`), initialized after Accessibility permission is granted
- `.env` loaded via `dotenvy` for dev convenience (gitignored)

### Frontend Stack

- React 18 + TypeScript (strict mode)
- Tailwind CSS v4 + custom CSS variables for light/dark theme
- Vite v6 with multi-entry build (main + overlay)
- Tauri IPC via `@tauri-apps/api` `invoke()` and `listen()`

### App Icons

Logo 源文件在 `src-tauri/logo/`：

- **macOS**: 使用 `appicon.png`（白底圆角），生成 `icons/icon.icns` 及各尺寸 PNG
- **Windows**: 使用 `appicon0.png`（透明背景），生成 `icons/icon.ico`（需包含 16/32/48/256 多尺寸）

两套图标独立，修改一方不影响另一方。

### Updates

使用 `tauri-plugin-updater` 从 `zhkgo/nanowhisper` 的 GitHub Releases 获取签名更新包。

- 启动 10 秒后首次检查，之后每 4 小时检查一次；debug 构建跳过
- 下载完成后显示更新横幅，由用户点击“重启更新”安装
- **发布配置**：CI 合并 `src-tauri/tauri.release.conf.json`，生成 updater artifacts 并固定 macOS Developer ID
- **发布清单**：tag 构建自动生成 Release 附件 `latest.json`
- **更新签名**：公钥提交在 `tauri.conf.json`；匹配的私钥只能放在 GitHub Secrets 的 `TAURI_SIGNING_PRIVATE_KEY`，禁止提交到仓库
- **macOS 权限继承**：正式版本始终使用 `Developer ID Application: Jicai, Inc. (NDX2ZZ8U2R)`；本地安装包使用 Keychain 中长期固定的 `NanoWhisper Local Build`。不要在同一个安装路径混用两种签名渠道。

### CI/CD

GitHub Actions release workflow (`.github/workflows/release.yml`) triggered by `v*` tags. Builds for macOS ARM64, macOS x64, Linux x64, Windows x64.

### Windows 打包与签名

Tauri v2 的 Windows 打包涉及两套独立的签名体系：

1. **Authenticode 代码签名**（Windows SmartScreen 信任）
   - 通过 Azure Trusted Signing 完成
   - 使用微软官方 `signtool.exe` + `Azure.CodeSigning.Dlib.dll`（来自 NuGet 包 `Microsoft.ArtifactSigning.Client`）
   - CI 中生成 `nanowhisper-sign.cmd` 包装脚本，通过 `bundle.windows.signCommand` 集成到 `tauri build` 流程
   - 认证通过 `AZURE_CLIENT_ID/SECRET/TENANT_ID` 环境变量（EnvironmentCredential）

2. **Tauri updater ed25519 签名**（自动更新完整性验证）
   - 通过 `TAURI_SIGNING_PRIVATE_KEY` 和可选的 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 环境变量
   - Tauri 在构建末尾自动生成 `.sig` 文件

`signCommand` 必须在 updater `.sig` 生成前完成。不要改为 post-build Authenticode 签名，否则安装包内容变化后 updater 验签会失败。

`createUpdaterArtifacts: true` 使用 Tauri v2 格式：Linux 为 `.AppImage` + `.sig`，Windows 为 `-setup.exe` + `.sig`，macOS 为 `.app.tar.gz` + `.sig`。
