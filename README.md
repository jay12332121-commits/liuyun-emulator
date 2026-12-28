# 流雲模擬器 Windows 版 — 實例管理＋畫面嵌入＋鍵鼠映射 v0.2.1

Tauri 2 外殼（Rust＋Web 前端）＋ Google 官方 Android Emulator 引擎。
不自研虛擬化、不使用雷電等第三方模擬器的程式碼與素材。

## 第一頁功能
- 首次啟動：勾選同意 Android SDK 授權後，從 Google 官方下載 cmdline-tools、platform-tools、emulator、Android 14 google_apis 系統映像；無 Java 時從 Adoptium 官方下載 Temurin JRE 17。安裝包不內含 SDK/映像（授權禁止轉散布）。
- 環境檢查：SDK、Java、硬體加速（emulator -accel-check，WHPX）狀態顯示；加速未就緒附官方引導連結。
- 實例管理：列表（名稱/API/解析度/RAM/核心/執行狀態）、建立（名稱/API 31–35/解析度/RAM/核心）、啟動（官方模擬器視窗）、停止（adb emu kill）、刪除。
- 拖放裝 APK：拖 .apk 進視窗，安裝到執行中的實例（adb install -r -g）。
- 截圖：adb screencap，存到 %LOCALAPPDATA%\LiuyunEmulator\screenshots 並在介面預覽。
- 已有 Android Studio SDK 時自動沿用，不重複下載。

## 第二頁功能（v0.2.0）
- 畫面嵌入（**預覽級**）：實例「嵌入啟動」以 `-no-window` 啟動不開官方視窗，主視窗內以 adb screencap 輪詢顯示畫面，介面即時顯示實際 fps。滑鼠短按=點按、拖曳=滑動，經 adb input 轉發；座標以比例換算，換解析度不失效。已執行實例也可「顯示預覽」附掛觀看。
- v0.2.1 預覽效能最佳化（v0.2.0 實機回報 0.7 fps 後）：①序號快取——原逐幀重跑 adb devices＋emu avd name 查序號，改快取 30 秒、擷取失敗失效；②後端縮圖轉 JPEG（image crate，僅 png/jpeg 特性）——流暢檔寬 540／品質 65（預設）、清晰檔寬 1080／品質 80，介面可切換，base64 體積由全解析度 PNG 大降；③前端管線化——擷取完成立即下一幀，不等固定 600ms 間隔，錯誤退避 800ms。預期明顯高於 0.7 fps，但瓶頸仍含 guest 端 screencap PNG 編碼與 adb 程序啟動，**不承諾串流級幀率**，以實機 fps 顯示為準。
- 擷取端評估：screencap 原始 RGBA（不加 -p）可省 guest 端 PNG 編碼，但傳輸量約 10MB/幀（1080×2400×4）且表頭格式隨 Android 版本變，未實機驗證前不採用；Android screencap 無 JPEG 輸出選項，不假設存在。
- 為何不用 gRPC 串流：官方 EmulatorController gRPC（`-qt-hide-window -grpc`，streamScreenshot/sendTouch/sendKey）需 tonic+prost 建置期編譯 .proto（需 protoc），且串流行為無法在開發環境驗證，GitHub Actions 建置風險高；本版先以預覽級交付，串流級列後續專版評估。workflow 不需修改。
- 鍵鼠映射：Profile 可新增/切換，存 `%LOCALAPPDATA%\LiuyunEmulator\keymap-profiles.json`；映射型別：按鍵→座標點按（點預覽定座標、比例儲存、畫面標記顯示）、方向滑動（WASD 預設）、Android keyevent（返回/Home/Enter/刪除/空白/最近應用）。預覽取得焦點時生效。
- 多開克隆：停止狀態實例可克隆（複製 AVD 目錄、改名、跳過鎖定檔與快照，首次冷開機）；執行中拒絕克隆防資料損壞。
- 實體鍵盤：hw.keyboard=yes（v0.1.2 已驗證打字可用）。

## 誠實限制
- google_apis 映像無 Google Play 商店、無 Play 認證；高幀遊戲效能以官方引擎為上限，不承諾取代雷電玩重度手遊。
- 畫面嵌入是預覽級不是串流級：v0.2.0 實機 0.7 fps，v0.2.1 最佳化後待實機驗證，不適合即時遊戲操作，流暢操作請用一般啟動的官方視窗；映射在預覽模式有 adb 轉發延遲。
- 巨集、快照、gRPC 串流嵌入列後續，未實作前不放假按鈕。
- gRPC 串流級後續專版方案（未實作）：啟動改 `-qt-hide-window -grpc <port>`，Rust 端 tonic＋prost＋tonic-build，build.rs 以 vendored protoc（protoc-bin-vendored crate，免改 workflow 裝 protoc）編譯精簡版 emulator_controller.proto（Apache-2.0，註明來源）；streamScreenshot 訂閱幀流、sendTouch/sendKey 轉發輸入。風險：proto 與引擎版本相容、串流背壓與斷線重連、建置時間增加，皆需實機驗證；workflow 最小修改為零（vendored protoc）或加一步安裝 protoc。專版立項時再做，不與預覽級混版。
- 雙引擎規劃（總經理 2026-12-28 決定先用官方引擎、後續可加）：引擎抽象層（建立/啟動/停止/裝 APK/截圖統一介面），實例建立時選引擎；第二引擎候選 BlissOS＋QEMU（Windows 可行性與效能待實驗驗證），Waydroid/redroid 僅 Linux 不列 Windows 第二引擎。未實作前不放假選項。
- 安裝包未簽名，Windows SmartScreen 會跳警告，需手動「其他資訊 → 仍要執行」；正式簽名憑證另行決定。
- 本專案在 Linux 環境撰寫；v0.1.0–v0.1.2 已於 2026-12-28 GitHub Windows 建置成功並實機驗證（元件下載、WHPX 加速綠燈、建實例、啟動、實體鍵盤可用）。v0.2.0 已實機安裝，嵌入預覽回報 0.7 fps；v0.2.1 效能最佳化尚未建置/實機驗證（image crate 新增相依，首次建置時間會增加），建置失敗請把 Actions 紅色步驟截圖回報修正。

## v0.1.1 穩定化清單（2026-12-28）
- 首次下載：失敗自動重試 3 次、已就緒元件跳過不重下、半成品（損壞 JRE/cmdline-tools）偵測重裝、完成後逐項驗證不假成功、磁碟空間提示、錯誤訊息繁體中文並提示網址可能更新。
- 環境檢查：修正加速偵測誤判（not installed 不再誤判可用）、Java 驗版本需 17+（舊版自動補裝）、cmdline-tools 完整性檢查、Java 缺失也顯示安裝卡片。
- 實例：同名不再 --force 覆蓋、建立失敗清理半成品、規格/名稱後端驗證、啟動後 4 秒存活檢查並回報 log 原因、重複啟動攔截、停止等程序真的結束、刪除執行中先停妥才刪、adb 查不到時以程序命令列偵測執行中實例。
- APK/截圖：非 APK 略過逐檔回報、多檔彙總、無/多個執行中實例明確提示、開機完成才操作、安裝檢查 Success 字樣、截圖驗 PNG 檔頭、目錄自動建立。
- 介面：列表內容未變不重繪（防閃爍）、操作中按鈕鎖定、訊息上限防卡頓、所有外部指令加逾時防凍結。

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
