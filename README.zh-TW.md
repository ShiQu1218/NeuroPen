> **[English](./README.md)** | 繁體中文

<p align="center">
  <img src="./public/brand-icon.svg" alt="NeuroPen icon" width="160" />
</p>

<h1 align="center">NeuroPen</h1>

<p align="center">
  <strong>適用任何 Windows 應用程式的語音優先 AI</strong><br/>
  按住一個快捷鍵，就能直接口述、改寫選字內容，或對畫面截圖發問，不必切換視窗也不必自己搬運上下文。
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6?logo=windows" alt="Windows" />
  <img src="https://img.shields.io/badge/Framework-Tauri%20v2-FFC131?logo=tauri" alt="Tauri" />
  <img src="https://img.shields.io/badge/Frontend-React%2019%20%2B%20TypeScript-61DAFB?logo=react" alt="React" />
  <img src="https://img.shields.io/badge/Backend-Rust-DEA584?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT" />
</p>

<p align="center">
  <img src="./assets/demo/mode_B1.gif" alt="NeuroPen 快捷指令展示" width="920" />
</p>

---

## Table of Contents / 目錄

- [Why NeuroPen / 為什麼是 NeuroPen](#why-neuropen--為什麼是-neuropen)
- [Common Use Cases / 常見使用情境](#common-use-cases--常見使用情境)
- [Features / 功能特色](#features--功能特色)
- [Workflows / 工作流](#workflows--工作流)
- [Core Workflow Safeguards / 核心流程保護](#core-workflow-safeguards--核心流程保護)
- [UI Modules / 介面模組](#ui-modules--介面模組)
- [Supported Models / 支援模型](#supported-models--支援模型)
- [Getting Started (Users) / 使用者快速開始](#getting-started-users--使用者快速開始)
- [Getting Started (Developers) / 開發者指南](#getting-started-developers--開發者指南)
- [Project Structure / 專案結構](#project-structure--專案結構)
- [Configuration / 設定說明](#configuration--設定說明)
- [Community & Roadmap / 社群與路線圖](#community--roadmap--社群與路線圖)
- [CI/CD & Release / 自動化發佈](#cicd--release--自動化發佈)
- [Troubleshooting / 疑難排解](#troubleshooting--疑難排解)
- [Security & Privacy / 安全與隱私](#security--privacy--安全與隱私)
- [License / 授權](#license--授權)

---

## Why NeuroPen / 為什麼是 NeuroPen

很多 AI 工具的流程是先開網頁、貼文字、補上下文、再把結果貼回原本的 app。NeuroPen 反過來做這件事：你留在原本正在使用的 Windows 應用程式裡，用快捷鍵叫出 AI，處理完就繼續工作。

| 原本常見的阻力 | NeuroPen 怎麼解 |
|------|----------------|
| 要在編輯器、瀏覽器、聊天工具和 AI 分頁間切來切去 | 用全域快捷鍵直接在目前焦點 app 內觸發 |
| 要先複製文字出去，下 prompt，再貼回來 | 可直接改寫選字內容，或把結果安全注入回原本視窗 |
| 小任務也要走完整 AI 流程，很打斷思路 | 口述、翻譯、摘要、潤稿、追問都能用同一套流程完成 |
| 擔心貼錯地方或弄亂剪貼簿 | 注入前驗證焦點，流程結束後還原剪貼簿 |

---

## Common Use Cases / 常見使用情境

| 情境 | 實際感受 |
|------|----------|
| **隨處語音輸入** | 在 Notion、Word、聊天軟體或瀏覽器輸入框按住 `Alt + 反引號` 說話，放開就轉成文字 |
| **直接改寫選字內容** | 反白一段文字後，用 Quick Action 或直接說「幫我簡短一點」這類指令 |
| **不用切頁就翻譯** | 在任何 app 選字後，透過浮動操作快速轉成目標語言 |
| **對畫面上的內容提問** | 按 `Alt + S` 擷取區域，直接把截圖送進多模態預覽問答流程 |
| **不同 app 有不同規則** | 透過 App Profiles，針對不同應用自動套用語氣、語言、輸出模式與直接貼上設定 |

---

## Features / 功能特色

| 能力 | 實際價值 |
|------|----------|
| **全域語音擷取** | 用 `Alt + 反引號` 就能在任何 app 直接說話，不用先切去 AI 視窗 |
| **選字感知分流** | 系統會依你是否有選字，自動判斷是語音輸入、選字處理或助理問答 |
| **Quick Action 浮動操作** | 選字後立即出現可自訂的快捷指令入口 |
| **選取語音指令** | 對著反白文字直接說需求，讓 LLM 幫你改寫、翻譯、摘要或潤稿 |
| **助理對話** | 偵測喚醒詞後切到助理模式，支援串流回覆 |
| **改一次就記住** | 選取錯字後用「一律改寫為」修正，之後自動套用；也能把口語捷徑展開成較長的文字 |
| **音訊與影片檔** | 在「設定 → 語音工作流」把會議、課程或語音訊息轉成文字或 SRT 字幕 |
| **目前視窗內容** | 選用功能，預設關閉：不必選字，就能請助理處理目前視窗中看得到的文字 |
| **預覽或直接注入** | 可在 `PreviewStream` 先看結果，也可直接回填到目前焦點視窗 |
| **安全注入 + 復原** | 貼回前會驗證焦點視窗，並支援 `Alt + Z` 單步復原 |
| **截圖多模態** | `Alt + S` 擷取畫面後，直接開啟以圖片為上下文的問答流程 |
| **雲端與本地模型** | 支援 OpenAI GPT Transcribe、本地 Whisper、SenseVoice、Moonshine、Qwen3-ASR、Ollama、llama.cpp、LM Studio |
| **模型管理** | 可在 app 內安裝、切換、取消或刪除支援的本地 STT 與 Kokoro / Piper TTS 模型 |
| **App Profiles** | 依 app 自動套用語氣、提示詞附加、語言變體、輸出模式與直接貼上規則 |
| **歷史與系統匣流程** | 本地保存歷史紀錄、系統匣常駐、需要時快速叫出 |

錄音可在「設定 → 一般 → 快捷鍵」切換為免持模式：按一下開始，再按一下完成。浮動列也提供「完成」與「取消」；取消會丟棄尚未送出的錄音。LLM 潤飾支援清理贅詞、明確口頭更正及清單／郵件排版。

---

## Workflows / 工作流

| 工作流 | 觸發條件 | 你會得到什麼 |
|------|----------|----------------|
| **語音輸入** | 無選字 + `Alt + 反引號` + 無喚醒詞 | 語音先轉文字，必要時再潤飾或翻譯，最後顯示在預覽視窗或直接注入游標位置 |
| **快捷指令** | 有選字 + 點擊 Quick Action | 對選取文字做一次快速處理，結果顯示於預覽視窗 |
| **選取語音指令** | 有選字 + `Alt + 反引號` + 口述指令 | 根據你口述的需求改寫選字內容 |
| **助理對話** | 無選字 + 轉寫中偵測到喚醒詞 | 助理回應顯示於預覽視窗，或依設定直接注入 |
| **截圖提問** | `Alt + S` + 擷取區域 + 輸入問題 | 以截圖為上下文開啟多模態預覽問答流程 |

### 工作流展示

**語音輸入：說完就能繼續打字**
![語音輸入展示](./assets/demo/mode_A.jpg)

**快捷指令：不用複製貼上也能改寫選字**
![快捷指令展示](./assets/demo/mode_B1.gif)

**選取語音指令：直接對著選字說需求**
![選取語音指令展示](./assets/demo/mode_B2.gif)

## Core Workflow Safeguards / 核心流程保護

NeuroPen 主打的是「在任何 app 裡直接工作」，所以輸出安全和模型能力一樣重要。文字回填到其他應用前，系統會先走這套固定保護機制：

1. 鎖定前景視窗並暫存剪貼簿。
2. 執行 STT / LLM 處理。
3. 注入前再次驗證焦點視窗未變更。
4. 注入結果後還原原始剪貼簿。

若處理期間焦點改變，系統會取消注入、還原剪貼簿，並在預覽視窗顯示文字，避免貼到錯誤位置或遺失內容。

---

## UI Modules / 介面模組

- **Settings Window / 設定視窗**：集中設定 STT、LLM、TTS、快捷指令、熱鍵、歷史與 App Profiles。
- **Quick Action Icon / 劃詞浮動操作**：選字後出現的一鍵預設指令與自訂輸入入口。
- **Output Preview Window / 輸出預覽視窗**：支援串流輸出、追問、複製/取代與截圖附件預覽。
- **Recording Indicator / 錄音指示器**：用輕量浮窗提示錄音狀態與秒數。
- **History Panel / 歷史紀錄面板**：搜尋、複製與刪除本地歷史輸出。
- **Screenshot Overlay / 截圖區域選取層**：用來擷取畫面並串接截圖問答流程。
- **App Profiles / 應用程式設定檔**：依 app 優先順序自動切換語氣、提示詞附加、語言與輸出行為。

---

## Supported Models / 支援模型

### LLM Providers

| Provider | Type | Notes |
|----------|------|-------|
| OpenAI | Cloud | GPT-6 Luna（預設）及其他 GPT 模型 |
| Gemini | Cloud | Google Gemini 系列 |
| Claude | Cloud | Anthropic Claude 系列 |
| Grok | Cloud | xAI Grok 系列 |
| Qwen | Cloud | 阿里通義千問 |
| 豆包 (Doubao) | Cloud | 字節跳動豆包 |
| DeepSeek | Cloud | DeepSeek 系列 |
| Ollama | Local | 本地執行，預設 `http://127.0.0.1:11434` |
| llama.cpp | Local | OpenAI-compatible 本地 server，預設 `http://127.0.0.1:8080/v1/chat/completions` |
| LM Studio | Local | OpenAI-compatible 本地 server，預設 `http://127.0.0.1:1234/v1/chat/completions` |

### llama.cpp 設定方式

NeuroPen 可以透過 `llama.cpp` 的 OpenAI-compatible API 連到本地 `llama-server`。

1. 安裝 Windows CUDA 版 `llama.cpp` 並啟動 `llama-server`
2. 用 port `8080` 載入一個 GGUF 模型
3. 在 NeuroPen 的 Settings -> `LLM` 裡選 `llama.cpp (Local)`
4. `Model` 欄位填入目前 `llama-server` 載入的 model alias

範例：

```powershell
cd C:\llama.cpp
.\llama-server.exe -m "C:\path\to\model.gguf" --port 8080 -ngl 99
```

補充：

- NeuroPen 預設會連 `http://127.0.0.1:8080/v1/chat/completions`
- `llama.cpp` 在 NeuroPen 中不需要 API key
- 如果你用 `-hf ...` 啟動 `llama-server` 下載模型，GGUF 通常會快取在 `%LOCALAPPDATA%\llama.cpp`

### LM Studio 設定方式

NeuroPen 也可以透過 LM Studio 的 OpenAI-compatible API 連到本地 local server。

1. 先在 LM Studio 對你要用的模型按 `Load Model`
2. 模型載入完成後，打開 `Developer` 分頁並啟用 local server
3. server port 請維持 `1234`，因為 NeuroPen 目前固定連 `http://127.0.0.1:1234/v1/chat/completions`
4. 可先用瀏覽器開 `http://127.0.0.1:1234/v1/models`，或在 PowerShell 執行：

```powershell
Invoke-RestMethod http://127.0.0.1:1234/v1/models
```

5. 在 NeuroPen 的 Settings -> `LLM` 裡選 `LM Studio (Local)`
6. `Model` 欄位填 `/v1/models` 回傳裡的 `id`

補充：

- NeuroPen 預設會連 `http://127.0.0.1:1234/v1/chat/completions`
- LM Studio 在 NeuroPen 中預設不需要 API key；如果你在 local server 開了 auth，也可以填入
- 若已填入 API key，NeuroPen 會把它當成 bearer token 傳給 LM Studio
- 如果 `Invoke-RestMethod` 顯示「目標電腦拒絕連線」，代表 LM Studio local server 還沒真正啟動，光載入模型還不夠

### STT Engines

NeuroPen 會在按住熱鍵時錄音，放開後只送出一次最終轉錄，不會請求即時局部逐字稿。

| Engine | Type | Notes |
|--------|------|-------|
| OpenAI GPT Transcribe | Cloud | 預設高準確度選項，需要 API Key |
| Local Whisper | Local | 透過 whisper-rs / whisper.cpp，支援 CPU 與 GPU (Vulkan) |
| SenseVoice | Local | 本地 STT，多語辨識，支援 zh/en/ja/ko/yue |
| Moonshine | Local | 輕量英文本地 STT，偏重速度 |
| Qwen3-ASR | Local | Speech-LLM 本地 STT，支援 52 種語言與方言，本地中文辨識最強 |

### Local Whisper Models

| Model | Size | Speed | Accuracy |
|-------|------|-------|----------|
| Whisper Small | ~461 MB | Fast | Good |
| Whisper Medium | ~1.5 GB | Medium | Better |
| Whisper Large | ~2.9 GB | Slow | Best |
| Whisper Turbo | ~1.5 GB | Fast | Better |

### 其他本地 STT 模型

| 模型 | 引擎 | 語言涵蓋 | 安裝形式 | 說明 |
|------|------|----------|----------|------|
| SenseVoice Small | SenseVoice | 中文、英文、日文、韓文、粵語 | 多檔 bundle | 非 Whisper 路線的多語本地辨識選項 |
| Moonshine Base | Moonshine | 英文 | 多檔 bundle | 速度快、體積輕量 |
| Moonshine Tiny | Moonshine | 英文 | 多檔 bundle | 最小的本地 STT 選項，偏向速度優先 |
| Qwen3-ASR 0.6B | Qwen3-ASR | 52 種語言與方言 | 多檔 bundle（約 940 MB） | 本地準確度最高；約佔 2 GB 記憶體，中文輸出為簡體 |

本地 STT 補充：

- NeuroPen 的 STT 模型管理器支援安裝、取消下載、刪除與切換本地模型。
- STT 模型下拉選單只會顯示已安裝的本地模型。
- STT 語言選項支援 `auto`、`en`、`zh`、`ja`、`ko`、`de`、`fr`、`es`、`ru`、`ar`，但實際可用語言仍取決於你選的模型。

### TTS

| Engine | Notes |
|--------|-------|
| Kokoro TTS | 透過 sherpa-onnx 在 app 內執行；支援中文、英文與中英夾雜，103 個聲音，逐句播放 |
| Piper TTS | 需要 PATH 上有 `piper` CLI；用於德、法、西、俄、阿拉伯文聲音 |

### 內建 TTS 聲音

| 聲音 | 語言 | 品質 | Speakers | 說明 |
|------|------|------|----------|------|
| Kokoro v1.1 | zh-CN, en-US | high | 103 | 中英文推薦；單一約 140 MB 壓縮檔，不需 Piper CLI |
| Huayan | zh-CN | medium | 1 | Piper 中文女聲 |
| Lessac | en-US | medium | 1 | 自然語氣的英文助理聲音 |
| Thorsten | de-DE | medium | 1 | 德文男聲 |
| Siwis | fr-FR | medium | 1 | 法文單說話人聲音 |
| Sharvard | es-ES | medium | 2 | 可用 Speaker ID 切換的西文雙說話人聲音 |
| Irina | ru-RU | medium | 1 | 俄文單說話人聲音 |
| Kareem | ar-SA | medium | 1 | 阿拉伯文單說話人聲音 |

TTS 補充：

- 內建 TTS 模型管理器支援安裝、取消下載、刪除與設為目前使用中。
- 仍可手動填入自訂 `.onnx` 模型路徑。
- Speaker ID 主要用在 Sharvard 與 Kokoro 等多說話人模型（Kokoro：0–2 英文、3 以上中文；留空依偵測到的語言自動選擇）。
- 啟用 Kokoro 時只朗讀中文與英文，其他語言會改用已安裝的 Piper 聲音。

---

## Getting Started (Users) / 使用者快速開始

### System Requirements / 系統需求

- **OS**：Windows 10 (1809+) / Windows 11
- 麥克風
- （雲端模式）網路連線 + API Key
- （本地 STT）建議 8 GB+ RAM；支援 Vulkan 的 GPU 可加速（見下方相容列表），無 GPU 則自動使用 CPU

### GPU Acceleration / GPU 加速支援

本地 Whisper STT 透過 [Vulkan](https://www.vulkan.org/) 後端進行 GPU 加速，**不需要安裝任何額外驅動或 DLL** — 只要你的 GPU 驅動支援 Vulkan 即可。若 GPU 初始化失敗，通常會自動退回 CPU 執行。

| GPU 廠商 | 支援的顯卡 | 備註 |
|----------|-----------|------|
| **NVIDIA** | GeForce GTX 600 系列以上（Kepler+） | 驅動 496.76+ 建議 |
| **AMD** | Radeon HD 7700 系列以上（GCN 1.0+） | Radeon Software Adrenalin 驅動 |
| **Intel** | HD Graphics 520/530 以上（Skylake Gen9+）/ Arc 系列 | 內顯也支援 |

> **沒有獨立顯卡？** 大部分 2016 年後的 Intel 內顯都支援 Vulkan，仍可加速。完全不支援時通常會退回 CPU 執行。

### Installation / 安裝

1. 前往 [Releases](../../releases) 頁面下載最新 `.exe` 安裝檔
2. 執行安裝程式（NSIS installer）
3. 啟動 NeuroPen — 程式會常駐在系統匣

### First-Time Setup / 首次設定

1. 右鍵點擊系統匣圖示 → **設定**
2. **一般**：設定顯示語言、全域快捷鍵、喚醒詞
3. **LLM**：選擇 Provider、管理常用模型清單、設定輸出偏好語言、輸入 API Key（如 OpenAI）
4. **語音與 STT**：選擇 STT 模型、設定麥克風來源，並可安裝或切換本地 STT 模型
5. **TTS**：可選擇安裝 Kokoro 或 Piper 聲音、設為目前使用中，或保留手動 `.onnx` 路徑
6. 點「儲存」，即可開始使用

### Quick Usage / 快速上手

| 想做什麼 | 怎麼做 |
|----------|--------|
| 語音打字 | 在任何輸入框按 `Alt + 反引號` → 說話 → 放開 |
| 翻譯選字 | 選取文字 → 點浮動圖示 → 選「翻譯成英文」 |
| 語音改寫 | 選取文字 → 按快捷鍵 → 說「幫我改成正式語氣」 |
| 問 AI | 按快捷鍵 → 說「助理，幫我列出三個寫報告的技巧」 |
| 復原 | `Alt + Z` 還原上一次文字注入 |

---

## Getting Started (Developers) / 開發者指南

### Prerequisites / 環境需求

- [Node.js](https://nodejs.org/) 24.14.0（`.nvmrc`，npm 11.9.0）
- [Rust](https://www.rust-lang.org/) 1.93.1（`rust-toolchain.toml`）
- Windows 10/11
- [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/)
- （GPU 加速建置）[Vulkan SDK](https://vulkan.lunarg.com/sdk/home) — 僅編譯 `local-stt-gpu` 時需要

### Install & Run / 安裝與啟動

```bash
# Clone the repository
git clone https://github.com/your-username/NeuroPen.git
cd NeuroPen

# Verify your local toolchain matches the repo
npm run doctor

# Install frontend dependencies from the lockfile
npm ci

# Run in development mode (with hot-reload)
npm run tauri dev
```

### Environment Consistency / 環境一致性

- Node 版本由 `.nvmrc` 固定，npm 版本由 `package.json` 的 `packageManager` 固定
- Rust 版本由 `rust-toolchain.toml` 固定
- 開發前或調整 CI 前先執行 `npm run doctor`
- 建置 GPU 版本前可執行 `npm run doctor:gpu` 檢查 `VULKAN_SDK`

### Recommended Workflows / 建議開發流程

#### 1. 日常開發

平常開功能就用這個流程，不需要簽章金鑰。

```powershell
npm run doctor
npm ci
npm run tauri dev
```

#### 2. 本機測試 build（雲端 / 不含本地 STT）

適合快速產生本機執行檔給自己測試，不走簽章流程。

```powershell
npm run doctor
npm run build:exe
```

#### 3. 本機 CPU build（本地 STT，無 Vulkan）

適合要測支援本地 Whisper 的本機執行檔，但不需要 GPU 加速時。

```powershell
npm run doctor
npm run build:exe:local-stt
```

#### 4. 本機 GPU build（本地 STT + Vulkan）

適合要測支援本地 Whisper Vulkan 加速的本機執行檔。這個流程需要先設定 `VULKAN_SDK`，但一般本機開發仍然不需要簽章金鑰。

```powershell
npm run doctor:gpu
npm run build:exe:gpu
```

這幾個 script 會使用 `tauri build --no-bundle`，正確打包前端資產，並預設把 `CARGO_TARGET_DIR` 設成專案內的 `src-tauri/target`。若已設定 `CARGO_TARGET_DIR`，則保留自訂路徑；遇到長路徑相關的編譯錯誤時，可自行指定較短的路徑。

如果你的機器仍然遇到 Windows 路徑過長錯誤，再把 `subst` 當成備用方案：

```powershell
subst T: "C:\Users\YourUsername\path\to\NeuroPen"
cd T:\
npm run doctor:gpu
npm run build:exe:gpu
```

build 完成後，直接執行：

```powershell
.\src-tauri\target\release\neuropen.exe
```

這個 exe 可以跨重開機持續使用。只有你想要測試新的修改時，才需要重新 build。

#### 5. 正式簽章 release build

這個流程只給正式發版的 installer / updater 用。簽章私鑰和密碼不要提交到 repo，優先放在 GitHub Actions secrets。

- CI 發版：push `v*` tag，讓 [release.yml](./.github/workflows/release.yml) 從 GitHub secrets 讀取 `TAURI_SIGNING_PRIVATE_KEY` 與 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
- 本機在專案目錄簽章發版：只在目前 shell session 匯出這兩個環境變數，然後執行 `npm run build:bundle`、`npm run build:bundle:local-stt` 或 `npm run build:bundle:gpu`
- 不要把這兩個環境變數設成空字串；空值不是有效的簽章憑證
- 這些 bundle script 同樣預設把產物放在專案內的 `src-tauri/target`，並保留已設定的 `CARGO_TARGET_DIR`
- 這個 repo 的 `npm run tauri build` 會產生 NSIS installer 與 updater artifacts，所以必須提供有效的簽章憑證

### Build / 建置

有三種建置模式：

| 模式 | 指令 | 說明 |
|------|------|------|
| 不含本地 STT | `npm run tauri build` | 最小包，僅支援雲端 STT |
| 本地 STT (CPU) | `npm run tauri build -- --features local-stt` | 支援本地 Whisper，純 CPU |
| 本地 STT + GPU | `npm run tauri build -- --features local-stt-gpu` | 支援本地 Whisper + Vulkan GPU 加速（推薦，已包含 `local-stt`） |

#### GPU 建置步驟（`local-stt-gpu`）

1. **安裝 Vulkan SDK**

   從 [vulkan.lunarg.com](https://vulkan.lunarg.com/sdk/home) 下載並安裝。

2. **設定環境變數**

   ```powershell
   # PowerShell（永久設定到目前使用者）
   # 版本號請替換為你實際安裝的版本（如 1.4.341.1）
   setx VULKAN_SDK "C:\VulkanSDK\<你的版本號>"
   ```

   設定後**重開終端機**讓變數生效。

3. **建置**

   ```powershell
   npm run tauri build -- --features local-stt-gpu
   ```

4. **（選用）如果遇到路徑過長錯誤**

   Windows 預設有 260 字元路徑限制。兩種解法：

   - **方法 A**：啟用長路徑支援（需管理員 + 重開機）
     ```powershell
     reg add "HKLM\SYSTEM\CurrentControlSet\Control\FileSystem" /v LongPathsEnabled /t REG_DWORD /d 1 /f
     ```

   - **方法 B**：用 `subst` 映射短路徑（不需重開機）
     ```powershell
     # 路徑請替換為你的專案實際位置（須為 ASCII 路徑）
     subst T: "C:\Users\YourUsername\path\to\NeuroPen"
     cd T:\
     npm run tauri build -- --features local-stt-gpu
     ```

Build output:
- Executable: `src-tauri/target/release/neuropen.exe`
- Installer (NSIS): `src-tauri/target/release/bundle/nsis/`

### Output Types / 產物類型

- 只要本機執行檔：使用 `npm run build:exe`、`npm run build:exe:local-stt` 或 `npm run build:exe:gpu`，然後執行 `.\src-tauri\target\release\neuropen.exe`
- 要正式簽章 installer / updater bundle：使用 `npm run build:bundle`、`npm run build:bundle:local-stt` 或 `npm run build:bundle:gpu`

### Key Technologies / 關鍵技術

| Layer | Technology |
|-------|-----------|
| Desktop Framework | Tauri v2 |
| Frontend | React 19, TypeScript, Vite 7, TailwindCSS, Zustand |
| Backend | Rust, Tokio (async runtime) |
| Audio Capture | cpal |
| Local STT | whisper-rs (whisper.cpp bindings) |
| HTTP Client | reqwest (streaming support) |
| Windows Integration | windows crate (UI Automation, SendInput, Clipboard) |
| Credential Storage | keyring (Windows Credential Manager) |

### Modularization Status / 模組化現況

- **Frontend**：IPC 呼叫已集中到 `src/services/*`，`useMainWindowController` 主要事件流已拆至 `src/hooks/mainWindow/*`。
- **Frontend orchestration / 前端協調層**：共用的 controller / 啟動初始化邏輯與 STT 最終路由 helper 已抽到 `src/hooks/mainWindow/controllerHelpers.ts` 與 `src/hooks/mainWindow/sttFinalRouterHelpers.ts`，讓主 hooks 更精簡但不改變既有行為。
- **i18n**：`src/i18n/messages.ts` 已改為聚合層，並依 domain 拆分至 `src/i18n/messages/{settings,preview,history,common}.ts`。
- **Store**：`useAppStore` 的型別與 defaults 已抽到 `appStoreTypes.ts`、`appStoreDefaults.ts`，同時保留既有匯出相容性。
- **Runtime safety / 執行期穩定性**：近期也補強了 session reset 覆蓋範圍、剪貼簿失敗時的還原流程，以及 history 狀態的容錯處理，以降低殘留 UI 狀態與隱性失敗路徑。
- **Rust backend**：command 實作已分組到 `src-tauri/src/commands/*`，STT / LLM helper 也已下沉到子模組。

---

## Project Structure / 專案結構

```
NeuroPen/
├── src/                                  # Frontend (React + TypeScript)
│   ├── App.tsx                           #   Main app entry & window router
│   ├── i18n.ts                           #   i18n public API (translate/useI18n)
│   ├── hooks/
│   │   ├── useMainWindowController.ts    #   Main orchestrator hook
│   │   └── mainWindow/                   #   Listener + orchestration helpers
│   │       ├── controllerHelpers.ts
│   │       ├── sttFinalRouterHelpers.ts
│   │       └── ...                       #   selection/screenshot/STT route modules
│   ├── services/                         #   IPC service layer (Tauri command wrappers)
│   ├── i18n/
│   │   ├── catalog.ts
│   │   ├── messages.ts                   #   Aggregator
│   │   ├── localeOverrides.ts
│   │   └── messages/                     #   Domain dictionaries
│   │       ├── settings.ts
│   │       ├── preview.ts
│   │       ├── history.ts
│   │       └── common.ts
│   ├── store/
│   │   ├── useAppStore.ts
│   │   ├── appStoreTypes.ts
│   │   └── appStoreDefaults.ts
│   ├── components/
│   │   ├── Settings.tsx
│   │   └── settings/
│   └── utils/
│
├── src-tauri/                            # Backend (Rust)
│   ├── src/
│   │   ├── main.rs
│   │   ├── lib.rs                        #   Tauri app assembly & command registration
│   │   ├── commands/                     #   Grouped command handlers
│   │   ├── stt.rs
│   │   ├── stt/                          #   STT submodules (models/api_keys)
│   │   ├── llm.rs
│   │   └── llm/                          #   LLM helper submodules (formatting)
│   └── Cargo.toml
│
├── public/                               # Static assets
├── .github/workflows/
│   ├── validate.yml                      # PR / push 自動驗證
│   └── release.yml                       # tag push 後建立 Draft Release
├── package.json
├── tsconfig.json
├── vite.config.ts
└── tailwind.config.js
```

---

## Configuration / 設定說明

| Category | Options |
|----------|---------|
| **一般 (General)** | 顯示語言、全域快捷鍵、喚醒詞、開機自動啟動 |
| **語音與 STT (Voice & STT)** | STT 引擎選擇、本地模型管理（安裝/刪除/切換）、麥克風來源、STT 輸出策略（純 STT / LLM 潤飾）、智慧標點、詞彙庫匯入 |
| **快捷指令 (Quick Actions)** | 新增、編輯、刪除 Quick Action 指令 |
| **LLM** | 輸出模式（預覽串流 / 直接注入）、Provider、常用模型清單、Model、輸出偏好語言、API Key、多模態開關 |
| **應用程式設定檔 (App Profiles)** | 依關鍵字匹配應用程式（如 Notion、VS Code、LINE）：語調提示、額外提示詞、語言覆蓋、輸出模式覆蓋、直接貼上 — 優先順序由上而下，首配對勝出 |

---

## Community & Roadmap / 社群與路線圖

- 先看 [CONTRIBUTING.md](./CONTRIBUTING.md)，裡面有本機開發、OpenSpec 流程與驗證要求。
- 社群互動規範放在 [CODE_OF_CONDUCT.md](./CODE_OF_CONDUCT.md)。
- 目前公開的優先方向整理在 [ROADMAP.md](./ROADMAP.md)。
- 後續版本與文件更新會記錄在 [CHANGELOG.md](./CHANGELOG.md)。
- GitHub issue / PR 流程由 [`.github/ISSUE_TEMPLATE`](./.github/ISSUE_TEMPLATE) 與 [`.github/PULL_REQUEST_TEMPLATE.md`](./.github/PULL_REQUEST_TEMPLATE.md) 引導。

NeuroPen 目前仍是持續迭代中的 Windows-first 專案。建議先從小而明確的 PR 開始；若是較大的行為變更或架構調整，先開 issue 對齊 OpenSpec capability 與 review 範圍。

維護者目標是在專案活躍監看期間，約一週內完成新 issue / PR 的初步分流，但不保證固定回覆時間。

---

## Versioning / 版本管理

版本號集中由 `npm version` 管理，自動同步到所有設定檔：

```bash
npm version patch   # 0.1.1 → 0.1.2
npm version minor   # 0.1.1 → 0.2.0
npm version major   # 0.1.1 → 1.0.0
```

執行後會自動：
1. 更新 `package.json` 版本號
2. 同步到 `src-tauri/tauri.conf.json` 和 `src-tauri/Cargo.toml`
3. 建立 git commit 與 git tag（如 `v0.1.2`）

> **同步腳本**：`scripts/sync-version.js`，由 `package.json` 的 `"version"` hook 自動觸發。

---

## CI/CD & Release / 自動化發佈

本專案使用 GitHub Actions 自動建置。推送 `v*` 標籤即觸發：

```bash
# Bump version and push tag to trigger auto-build
npm version patch
git push origin main --tags
```

CI 完成後會在 **Releases** 頁面建立包含安裝檔的 Draft Release。

> **Note**: 雲端 CI 預設啟用 `local-stt` (CPU)。若需 GPU 加速，請使用 `local-stt-gpu` feature（Vulkan 後端，GPU 不可用時通常退回 CPU）。

---

## Troubleshooting / 疑難排解

| Problem | Solution |
|---------|----------|
| 更新後 UI 沒變 | 確認執行的是 `src-tauri/target/release/neuropen.exe`，或重新安裝 NSIS 包覆蓋舊版 |
| Ollama 無法連線 | 確認 Ollama 正在執行且 `localhost:11434` 可存取，模型名稱與已安裝模型一致 |
| llama.cpp 無法連線 | 確認 `llama-server` 正在執行且 `localhost:8080/v1/chat/completions` 可連線，模型名稱需與 server 載入的 model alias 一致 |
| LM Studio 無法連線 | 確認 LM Studio local server 已啟用且 `localhost:1234/v1/chat/completions` 可連線，模型名稱需與目前提供的 model id 一致 |
| 取代失敗 / 焦點錯誤 | NeuroPen 僅對快捷鍵觸發時的焦點視窗注入；若焦點在處理期間改變，文字會改在預覽視窗顯示 |
| Quick Action 圖示未出現 | 部分應用（遊戲、自繪介面）不支援 UI Automation API，改用「選取語音指令 (B2)」路徑 |
| 模擬輸入被封鎖 | 部分 Electron app / 遊戲封鎖 Ctrl+V 模擬，請手動貼上 |

---

## Security & Privacy / 安全與隱私

- **焦點驗證**：注入前確認目標視窗未改變，防止輸入到非預期位置
- **剪貼簿保護**：操作前暫存、操作後還原，不污染使用者剪貼簿內容
- **安全儲存**：API Key 使用 Windows Credential Manager (keyring) 加密儲存
- **無後台上傳**：所有 AI 呼叫僅在使用者主動觸發時發生
- **專業詞彙**：選用雲端語音引擎時，詞彙庫（可能包含客戶或病患姓名）會以辨識關鍵字傳送給 OpenAI


---

## License / 授權

This project is licensed under the [MIT License](./LICENSE).
