# 流雲模擬器 Windows 版 — 第一頁 MVP（實例管理）

Tauri 2 外殼（Rust＋Web 前端）＋ Google 官方 Android Emulator 引擎。
不自研虛擬化、不使用雷電等第三方模擬器的程式碼與素材。

## 第一頁功能
- 首次啟動：勾選同意 Android SDK 授權後，從 Google 官方下載 cmdline-tools、platform-tools、emulator、Android 14 google_apis 系統映像；無 Java 時從 Adoptium 官方下載 Temurin JRE 17。安裝包不內含 SDK/映像（授權禁止轉散布）。
- 環境檢查：SDK、Java、硬體加速（emulator -accel-check，WHPX）狀態顯示；加速未就緒附官方引導連結。
- 實例管理：列表（名稱/API/解析度/RAM/核心/執行狀態）、建立（名稱/API 31–35/解析度/RAM/核心）、啟動（官方模擬器視窗）、停止（adb emu kill）、刪除。
- 拖放裝 APK：拖 .apk 進視窗，安裝到執行中的實例（adb install -r -g）。
- 截圖：adb screencap，存到 %LOCALAPPDATA%\LiuyunEmulator\screenshots 並在介面預覽。
- 已有 Android Studio SDK 時自動沿用，不重複下載。

## 誠實限制
- google_apis 映像無 Google Play 商店、無 Play 認證；高幀遊戲效能以官方引擎為上限，不承諾取代雷電玩重度手遊。
- 鍵鼠映射、巨集、快照、gRPC 畫面嵌入列第二頁，第一頁沒有假按鈕。
- 安裝包未簽名，Windows SmartScreen 會跳警告，需手動「其他資訊 → 仍要執行」；正式簽名憑證另行決定。
- 本專案在 Linux 環境撰寫，Rust 程式碼未經編譯驗證；第一次 GitHub 建置即是驗證，失敗請把 Actions 紅色步驟截圖回報修正。

## 建置（GitHub Actions Windows runner）
本機無 Rust/Windows 工具鏈，建置走雲端：
1. 建立私人 repo（例如 liuyun-emulator，Private），把本資料夾內容上傳到 repo 根目錄。
   - Muse GitHub App 無 Workflows 權限，`.github/workflows/build-windows.yml` 需本人經 GitHub 網頁建立/貼上（Add file → Create new file，檔名填該路徑，貼上檔案內容；確認最後一行是 `retention-days: 14`，避免貼上截斷）。
   - 其餘檔案可經連接器上傳（文字檔）或網頁上傳；圖示 .ico/.png 是二進位，經連接器無法傳，需網頁上傳或之後改由建置流程產生。
2. push 到 main 或 Actions 分頁手動 Run workflow 觸發建置（約 10–25 分鐘）。
3. 建置完成在該次執行頁下載 artifact `liuyun-emulator-windows-installer`，內含 NSIS 安裝程式 .exe。

## 實機驗收步驟
1. 安裝後開啟流雲模擬器，確認環境晶片顯示 SDK 未安裝。
2. 勾選同意授權 → 開始下載安裝，觀察進度訊息到「安裝完成」（約 1–2GB）。
3. 確認加速晶片；未就緒依引導開 WHPX 與 BIOS 虛擬化後重新檢查。
4. 建立實例（預設 Android 14、1080×2400、4GB、4 核）→ 啟動，官方模擬器視窗出現並開機進桌面。
5. 拖一個 .apk 進流雲視窗，確認安裝成功訊息，模擬器內可開啟該 App。
6. 按截圖，確認預覽與存檔路徑。
7. 停止、刪除實例各試一次；截圖回報任何錯誤訊息。

## 電腦需求
Windows 10 1803+/Windows 11、BIOS 開 VT-x/SVM、建議 16GB RAM、SSD 預留 16GB 以上。

## 檔案結構
- `src/` 前端（index.html、styles.css、main.js，繁體中文介面）
- `src-tauri/` Rust 後端（src/lib.rs 全部指令邏輯）、tauri.conf.json、capabilities、icons（自製流雲圖示）
- `.github/workflows/build-windows.yml` Windows 建置 workflow（短版）
- `package.json` Tauri CLI

授權：Tauri MIT/Apache 2.0；Android SDK 元件依 Google SDK 授權由使用者同意後官方下載，本專案不散布。
