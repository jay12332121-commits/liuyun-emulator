// 流雲模擬器 Windows 版 — 第一頁實例管理＋第二頁畫面嵌入/鍵鼠映射/克隆
// v0.3.0 嵌入改官方 gRPC 串流（-qt-hide-window -grpc，streamScreenshot RGBA8888
// 伺服器端縮放，後端轉 JPEG 推前端）；adb screencap 輪詢保留作 fallback
// （非嵌入啟動的實例、串流失敗時），介面誠實標示串流級/fallback 與實際 fps。
// 底層呼叫 Google 官方 Android Emulator / SDK 工具，不內含、不轉散布 SDK 元件：
// 首次啟動經使用者同意授權後，才從 Google 官方下載。
// 注意：本程式碼在 Linux 環境撰寫，未經 Windows 編譯驗證（見 README）。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

// 官方 EmulatorController gRPC client（精簡 proto，見 proto/emulator_controller.proto）
pub mod emu {
    tonic::include_proto!("android.emulation.control");
}
use emu::emulator_controller_client::EmulatorControllerClient;

const CMDLINE_TOOLS_URL: &str =
    "https://dl.google.com/android/repository/commandlinetools-win-11076708_latest.zip";
const TEMURIN_JRE_URL: &str =
    "https://api.adoptium.net/v3/binary/latest/17/ga/windows/x64/jre/hotspot/normal/eclipse";

// ---------- 路徑 ----------

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn app_root() -> PathBuf {
    local_app_data().join("LiuyunEmulator")
}

/// 優先用流雲自己的 SDK 目錄；若使用者已有 Android Studio 的 SDK 就沿用，不重複下載。
fn sdk_root() -> PathBuf {
    let own = app_root().join("Sdk");
    if own.join("emulator").join("emulator.exe").exists() {
        return own;
    }
    let studio = local_app_data().join("Android").join("Sdk");
    if studio.join("emulator").join("emulator.exe").exists() {
        return studio;
    }
    own
}

fn emulator_exe() -> PathBuf {
    sdk_root().join("emulator").join("emulator.exe")
}
fn adb_exe() -> PathBuf {
    sdk_root().join("platform-tools").join("adb.exe")
}
fn sdkmanager_bat() -> PathBuf {
    sdk_root()
        .join("cmdline-tools")
        .join("latest")
        .join("bin")
        .join("sdkmanager.bat")
}
fn avdmanager_bat() -> PathBuf {
    sdk_root()
        .join("cmdline-tools")
        .join("latest")
        .join("bin")
        .join("avdmanager.bat")
}

fn bundled_java_home() -> Option<PathBuf> {
    let dir = app_root().join("jre");
    let entries = fs::read_dir(&dir).ok()?;
    for e in entries.flatten() {
        let p = e.path();
        if p.join("bin").join("java.exe").exists() {
            return Some(p);
        }
    }
    None
}

/// 解析 java -version 輸出的主版本（1.8 視為 8）。sdkmanager 需要 Java 17+，
/// 舊版 Java 存在但不能用，必須驗版本不能只看指令是否存在。
fn java_major_version(text: &str) -> Option<u32> {
    let start = text.find("version")?;
    let rest = &text[start..];
    let quoted = rest.split('"').nth(1)?;
    let mut parts = quoted.split('.');
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn java_cmd_ready(program: &str) -> bool {
    match run_cmd_timeout(program, &["-version"], 15) {
        Ok(t) => java_major_version(&t).map(|v| v >= 17).unwrap_or(false),
        Err(e) => java_major_version(&e).map(|v| v >= 17).unwrap_or(false),
    }
}

fn java_ready() -> bool {
    if let Some(jh) = bundled_java_home() {
        // 下載中斷可能留下損壞的 JRE，實際跑一次驗證，不能只看檔案存在。
        if java_cmd_ready(&jh.join("bin").join("java.exe").to_string_lossy()) {
            return true;
        }
    }
    java_cmd_ready("java")
}

/// cmdline-tools 完整性：bat 存在但 lib 缺失（下載/複製中斷）視為未安裝。
fn cmdline_ready() -> bool {
    if !sdkmanager_bat().exists() || !avdmanager_bat().exists() {
        return false;
    }
    let lib = sdk_root().join("cmdline-tools").join("latest").join("lib");
    fs::read_dir(&lib).map(|mut d| d.next().is_some()).unwrap_or(false)
}

// ---------- 程序執行 ----------

fn base_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW，避免跳出黑色視窗
    }
    if let Some(jh) = bundled_java_home() {
        cmd.env("JAVA_HOME", &jh);
        let path = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{};{}", jh.join("bin").display(), path));
    }
    cmd
}

/// 執行並回傳 (成功?, stdout+stderr)。所有外部指令都有逾時，避免 adb/sdkmanager
/// 卡住時介面跟著凍結；stdout/stderr 用執行緒讀取，避免管線塞滿死鎖。
fn run_cmd_core(
    program: &str,
    args: &[&str],
    stdin_text: Option<&str>,
    timeout_secs: u64,
) -> Result<(bool, String), String> {
    use std::io::{Read, Write};
    let mut cmd = base_command(program);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_text.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("無法執行 {}：{}", program, e))?;
    if let Some(text) = stdin_text {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!(
                        "{} 執行逾時（超過 {} 秒已強制停止），請檢查網路或實例狀態後重試。",
                        program, timeout_secs
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("等待 {} 結束失敗：{}", program, e)),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr)
    );
    Ok((status.success(), text))
}

fn tail_text(text: &str, max: usize) -> String {
    text.chars()
        .rev()
        .take(max)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// 執行並回傳 stdout+stderr；非零結束碼回 Err（附輸出尾段方便判讀）。
fn run_cmd_timeout(program: &str, args: &[&str], timeout_secs: u64) -> Result<String, String> {
    run_cmd_in_timeout(program, args, None, timeout_secs)
}

fn run_cmd_in_timeout(
    program: &str,
    args: &[&str],
    stdin_text: Option<&str>,
    timeout_secs: u64,
) -> Result<String, String> {
    let (ok, text) = run_cmd_core(program, args, stdin_text, timeout_secs)?;
    if ok {
        Ok(text)
    } else {
        Err(format!(
            "{} 執行失敗：\n{}",
            program,
            tail_text(&text, 1200)
        ))
    }
}

fn powershell(script: &str) -> Result<String, String> {
    powershell_timeout(script, 300)
}

fn powershell_timeout(script: &str, timeout_secs: u64) -> Result<String, String> {
    // ErrorActionPreference=Stop：否則 PowerShell 錯誤可能仍回傳結束碼 0，造成假成功。
    let full = format!("$ErrorActionPreference='Stop'; {}", script);
    run_cmd_timeout(
        "powershell",
        &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &full],
        timeout_secs,
    )
}

fn ps_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

// ---------- 環境檢查 ----------

#[derive(Serialize)]
struct EnvStatus {
    sdk_path: String,
    emulator_ready: bool,
    adb_ready: bool,
    cmdline_ready: bool,
    java_ready: bool,
    accel_text: String,
    accel_ok: bool,
    setup_needed: bool,
}

/// 解析 -accel-check 輸出。注意「not installed / not usable」也含 installed/usable，
/// 必須先排除否定句，否則會誤判加速可用。
fn accel_ok_from(text: &str, exit_ok: bool) -> bool {
    let t = text.to_lowercase();
    if t.contains("not installed")
        || t.contains("not usable")
        || t.contains("not available")
        || t.contains("unusable")
        || t.contains("is not")
    {
        return false;
    }
    exit_ok && (t.contains("usable") || t.contains("installed"))
}

fn accel_status() -> (String, bool) {
    if !emulator_exe().exists() {
        return ("尚未安裝模擬器引擎".to_string(), false);
    }
    match run_cmd_core(&emulator_exe().to_string_lossy(), &["-accel-check"], None, 20) {
        Ok((exit_ok, text)) => {
            let ok = accel_ok_from(&text, exit_ok);
            (text.trim().to_string(), ok)
        }
        Err(e) => (e, false),
    }
}

fn env_status() -> EnvStatus {
    let emulator_ready = emulator_exe().exists();
    let adb_ready = adb_exe().exists();
    let cmdline = cmdline_ready();
    let java = java_ready();
    let (accel_text, accel_ok) = accel_status();
    EnvStatus {
        sdk_path: sdk_root().display().to_string(),
        emulator_ready,
        adb_ready,
        cmdline_ready: cmdline,
        java_ready: java,
        accel_text,
        accel_ok,
        // Java 缺失時 sdkmanager/avdmanager 不能用，也要顯示安裝卡片補裝。
        setup_needed: !(emulator_ready && adb_ready && cmdline && java),
    }
}

#[tauri::command]
async fn check_environment() -> EnvStatus {
    tauri::async_runtime::spawn_blocking(env_status)
        .await
        .unwrap_or_else(|_| EnvStatus {
            sdk_path: String::new(),
            emulator_ready: false,
            adb_ready: false,
            cmdline_ready: false,
            java_ready: false,
            accel_text: "環境檢查執行失敗，請按重新檢查。".to_string(),
            accel_ok: false,
            setup_needed: true,
        })
}

// ---------- 首次啟動：授權同意後官方下載 ----------

fn log(app: &AppHandle, msg: &str) {
    let _ = app.emit("setup-log", msg.to_string());
}

/// 下載並解壓縮，失敗自動重試 3 次；每次重試前清掉半成品 zip，
/// 已成功下載的元件由呼叫端檢查存在後跳過，不重下。
fn download_and_unzip(app: &AppHandle, url: &str, dest_dir: &Path, label: &str) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("無法建立目錄 {}：{}", dest_dir.display(), e))?;
    let zip = dest_dir.join("download.zip");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        let _ = fs::remove_file(&zip);
        log(
            app,
            &format!("下載{}中（官方來源，第 {}/3 次嘗試）…", label, attempt),
        );
        let dl = powershell_timeout(
            &format!(
                "$ProgressPreference='SilentlyContinue'; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile {}",
                url,
                ps_quote(&zip)
            ),
            1800,
        );
        match dl {
            Ok(_) => {
                let size = fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
                if size < 1024 {
                    last_err = format!("下載檔案異常（僅 {} bytes）", size);
                    continue;
                }
                log(app, &format!("解壓縮{}中…", label));
                match powershell_timeout(
                    &format!(
                        "Expand-Archive -Force -Path {} -DestinationPath {}",
                        ps_quote(&zip),
                        ps_quote(dest_dir)
                    ),
                    600,
                ) {
                    Ok(_) => {
                        let _ = fs::remove_file(&zip);
                        return Ok(());
                    }
                    Err(e) => last_err = e,
                }
            }
            Err(e) => last_err = e,
        }
        if attempt < 3 {
            log(app, &format!("{}下載失敗，稍後自動重試…", label));
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    let _ = fs::remove_file(&zip);
    Err(format!(
        "{}下載失敗（已重試 3 次）。請檢查網路連線後再按一次開始下載安裝，已完成的元件不會重下；若持續失敗，可能是官方下載網址已更新，請把此訊息截圖回報。\n原始錯誤：{}",
        label,
        tail_text(&last_err, 800)
    ))
}

/// 安裝前檢查磁碟剩餘空間（元件約需 4GB 以上含映像與實例）。
fn check_disk_space(app: &AppHandle) {
    let script = format!(
        "(Get-PSDrive -Name ([IO.Path]::GetPathRoot({}))[0]).Free",
        ps_quote(&app_root())
    );
    if let Ok(out) = powershell_timeout(&script, 30) {
        if let Ok(free) = out.trim().parse::<u64>() {
            let free_gb = free as f64 / 1_073_741_824.0;
            log(app, &format!("磁碟剩餘空間約 {:.1} GB。", free_gb));
            if free_gb < 6.0 {
                log(app, "警告：剩餘空間偏低，下載或建立實例可能失敗，建議先清理磁碟。");
            }
        }
    }
}

fn run_setup(app: &AppHandle) -> Result<String, String> {
    let root = app_root();
    fs::create_dir_all(&root).map_err(|e| format!("無法建立程式目錄：{}", e))?;
    check_disk_space(app);

    // 1) Java（sdkmanager 需要 17+）；沒有或版本太舊就從 Adoptium 官方下載 Temurin JRE。
    //    已就緒的元件跳過不重下，中斷後重跑只補缺的部分。
    if java_ready() {
        log(app, "Java 已就緒，跳過下載。");
    } else {
        // 清掉可能損壞的舊 JRE 半成品再重下。
        let _ = fs::remove_dir_all(root.join("jre"));
        download_and_unzip(app, TEMURIN_JRE_URL, &root.join("jre"), "Java 執行環境")?;
        if !java_ready() {
            return Err("Java 下載後仍無法執行（需要 17 以上），請手動安裝 JDK 17 後再按開始下載安裝。".to_string());
        }
        log(app, "Java 就緒。");
    }

    // 2) Android cmdline-tools（Google 官方）；完整性不足（中斷半成品）就重裝。
    let sdk = sdk_root();
    if cmdline_ready() {
        log(app, "命令列工具已就緒，跳過下載。");
    } else {
        let tmp = root.join("cmdline-tmp");
        let _ = fs::remove_dir_all(&tmp);
        download_and_unzip(app, CMDLINE_TOOLS_URL, &tmp, "Android 命令列工具")?;
        // zip 內為 cmdline-tools/，需放到 <sdk>/cmdline-tools/latest/
        let latest = sdk.join("cmdline-tools").join("latest");
        fs::create_dir_all(&latest).map_err(|e| format!("無法建立目錄：{}", e))?;
        powershell(&format!(
            "Copy-Item -Recurse -Force {} {}",
            ps_quote(&tmp.join("cmdline-tools").join("*")),
            ps_quote(&latest)
        ))?;
        let _ = fs::remove_dir_all(&tmp);
        if !cmdline_ready() {
            return Err("命令列工具安裝後驗證失敗，請再按一次開始下載安裝重試。".to_string());
        }
        log(app, "命令列工具就緒。");
    }

    // 3) 接受 SDK 授權（使用者已在介面勾選同意，這裡代為回覆 yes）
    log(app, "接受 Android SDK 授權中…");
    let yes = "y\n".repeat(30);
    let sdk_arg = format!("--sdk_root={}", sdk.display());
    if let Err(e) = run_cmd_in_timeout(
        &sdkmanager_bat().to_string_lossy(),
        &[&sdk_arg, "--licenses"],
        Some(&yes),
        300,
    ) {
        log(app, &format!("授權接受步驟回報異常，繼續嘗試安裝元件：{}", tail_text(&e, 300)));
    }

    // 4) 安裝元件：只裝缺少的（sdkmanager 本身也會跳過已安裝版本）
    let image_pkg = "system-images;android-34;google_apis;x86_64";
    let image_img = sdk
        .join("system-images")
        .join("android-34")
        .join("google_apis")
        .join("x86_64")
        .join("system.img");
    let mut pkgs: Vec<&str> = Vec::new();
    if !adb_exe().exists() {
        pkgs.push("platform-tools");
    }
    if !emulator_exe().exists() {
        pkgs.push("emulator");
    }
    if !image_img.exists() {
        pkgs.push(image_pkg);
    }
    if pkgs.is_empty() {
        log(app, "模擬器引擎與系統映像已就緒，跳過下載。");
    } else {
        log(app, "下載模擬器引擎與系統映像中（約 1–2GB，請勿關閉視窗）…");
        let mut args: Vec<&str> = vec![&sdk_arg];
        args.extend(pkgs.iter().copied());
        run_cmd_timeout(&sdkmanager_bat().to_string_lossy(), &args, 3600).map_err(|e| {
            format!(
                "元件下載失敗，請檢查網路後再按一次開始下載安裝（已下載部分不會重下）。\n{}",
                e
            )
        })?;
    }

    // 5) 完成驗證，不假成功
    let mut missing: Vec<&str> = Vec::new();
    if !emulator_exe().exists() {
        missing.push("模擬器引擎");
    }
    if !adb_exe().exists() {
        missing.push("platform-tools");
    }
    if !image_img.exists() {
        missing.push("Android 14 系統映像");
    }
    if !missing.is_empty() {
        return Err(format!(
            "安裝未完成，缺少：{}。請再按一次開始下載安裝補齊。",
            missing.join("、")
        ));
    }
    log(app, "元件安裝完成並驗證通過。");
    Ok("安裝完成，可以建立第一個實例了。".to_string())
}

#[tauri::command]
async fn setup_sdk(app: AppHandle, agreed: bool) -> Result<String, String> {
    if !agreed {
        return Err("請先勾選同意 Android SDK 授權條款。".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || run_setup(&app))
        .await
        .map_err(|e| e.to_string())?
}

// ---------- 實例管理 ----------

#[derive(Serialize)]
struct Instance {
    name: String,
    api: String,
    width: String,
    height: String,
    ram_mb: String,
    cores: String,
    running: bool,
    serial: String,
}

fn avd_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".android")
        .join("avd")
}

fn parse_ini(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

/// 執行中的模擬器：AVD 名稱 -> serial（serial 可能為空，代表程序在跑但 adb 尚未連上）。
fn running_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    if !adb_exe().exists() {
        return map;
    }
    let mut need_fallback = false;
    match run_cmd_timeout(&adb_exe().to_string_lossy(), &["devices"], 20) {
        Ok(out) => {
            for line in out.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 && parts[0].starts_with("emulator-") {
                    if parts[1] == "device" {
                        let serial = parts[0].to_string();
                        match run_cmd_timeout(
                            &adb_exe().to_string_lossy(),
                            &["-s", &serial, "emu", "avd", "name"],
                            10,
                        ) {
                            Ok(name_out) => {
                                if let Some(name) = name_out.lines().next() {
                                    let name = name.trim().to_string();
                                    if !name.is_empty() && name != "OK" {
                                        map.insert(name, serial);
                                    } else {
                                        need_fallback = true;
                                    }
                                }
                            }
                            Err(_) => need_fallback = true,
                        }
                    } else {
                        // offline / unauthorized：程序可能還在開機，不能當成已停止。
                        need_fallback = true;
                    }
                }
            }
        }
        Err(_) => need_fallback = true,
    }
    if need_fallback {
        // adb 查不到時，從程序命令列找 qemu 的 -avd 名稱，避免重複啟動同一實例。
        if let Ok(out) = powershell_timeout(
            "Get-CimInstance Win32_Process -Filter \"Name like 'qemu-system%'\" | ForEach-Object { $_.CommandLine }",
            30,
        ) {
            for line in out.lines() {
                let tokens: Vec<&str> = line.split_whitespace().collect();
                for i in 0..tokens.len() {
                    if tokens[i] == "-avd" {
                        if let Some(name) = tokens.get(i + 1) {
                            let name = name.trim_matches('"').to_string();
                            map.entry(name).or_insert_with(String::new);
                        }
                    }
                }
            }
        }
    }
    map
}

fn list_instances_inner() -> Vec<Instance> {
    let running = running_map();
    let mut list = Vec::new();
    if let Ok(entries) = fs::read_dir(avd_home()) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().map(|x| x == "ini").unwrap_or(false) {
                let name = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let ini = parse_ini(&p);
                let avd_dir = ini
                    .get("path")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| avd_home().join(format!("{}.avd", name)));
                let cfg = parse_ini(&avd_dir.join("config.ini"));
                let api = cfg
                    .get("image.sysdir.1")
                    .map(|s| {
                        s.split("android-")
                            .nth(1)
                            .and_then(|t| t.split('\\').next())
                            .and_then(|t| t.split('/').next())
                            .unwrap_or("?")
                            .to_string()
                    })
                    .unwrap_or_else(|| "?".to_string());
                let serial = running.get(&name).cloned().unwrap_or_default();
                list.push(Instance {
                    running: running.contains_key(&name),
                    serial,
                    name,
                    api,
                    width: cfg.get("hw.lcd.width").cloned().unwrap_or_default(),
                    height: cfg.get("hw.lcd.height").cloned().unwrap_or_default(),
                    ram_mb: cfg.get("hw.ramSize").cloned().unwrap_or_default(),
                    cores: cfg.get("hw.cpu.ncore").cloned().unwrap_or_default(),
                });
            }
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

#[tauri::command]
async fn list_instances() -> Result<Vec<Instance>, String> {
    tauri::async_runtime::spawn_blocking(list_instances_inner)
        .await
        .map_err(|e| format!("讀取實例清單失敗：{}", e))
}

#[derive(Deserialize)]
struct CreateReq {
    name: String,
    api: String,
    width: u32,
    height: u32,
    dpi: u32,
    ram_mb: u32,
    cores: u32,
}

fn patch_config(avd_dir: &Path, updates: &[(&str, String)]) -> Result<(), String> {
    let cfg_path = avd_dir.join("config.ini");
    let text = fs::read_to_string(&cfg_path).map_err(|e| e.to_string())?;
    let mut lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
    for (key, value) in updates {
        let mut found = false;
        for line in lines.iter_mut() {
            // config.ini 可能有 "key = value" 空格寫法，逐行解析 key 比對。
            let line_key = line.split('=').next().unwrap_or("").trim();
            if line_key == *key {
                *line = format!("{}={}", key, value);
                found = true;
            }
        }
        if !found {
            lines.push(format!("{}={}", key, value));
        }
    }
    fs::write(&cfg_path, lines.join("\n") + "\n").map_err(|e| e.to_string())
}

fn avd_ini_path(name: &str) -> PathBuf {
    avd_home().join(format!("{}.ini", name))
}
fn avd_dir_path(name: &str) -> PathBuf {
    avd_home().join(format!("{}.avd", name))
}

/// 清理建立失敗留下的半成品（僅用於本次新建、確認原本不存在的實例）。
fn cleanup_avd_files(name: &str) {
    let _ = fs::remove_file(avd_ini_path(name));
    let _ = fs::remove_dir_all(avd_dir_path(name));
}

fn create_instance_inner(req: CreateReq) -> Result<String, String> {
    let name = req.name.trim().to_string();
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("實例名稱只能用英文、數字、底線與連字號（最長 64 字）。".to_string());
    }
    // Windows 保留裝置名不能當檔名
    let upper = name.to_uppercase();
    if ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str())
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper[3..].chars().all(|c| c.is_ascii_digit()))
    {
        return Err("這個名稱是 Windows 保留字，請換一個實例名稱。".to_string());
    }
    if !["31", "33", "34", "35"].contains(&req.api.as_str()) {
        return Err("不支援的 Android 版本。".to_string());
    }
    if !(320..=3840).contains(&req.width)
        || !(320..=3840).contains(&req.height)
        || !(120..=640).contains(&req.dpi)
        || !(512..=16384).contains(&req.ram_mb)
        || !(1..=16).contains(&req.cores)
    {
        return Err("規格數值超出合理範圍，請重新選擇。".to_string());
    }
    if !cmdline_ready() {
        return Err("尚未完成首次安裝，請先下載 SDK 元件。".to_string());
    }
    // 名稱衝突：絕不 --force 覆蓋既有實例資料
    if avd_ini_path(&name).exists() || avd_dir_path(&name).exists() {
        return Err(format!(
            "實例名稱「{}」已存在，請換一個名稱（既有實例不會被覆蓋）。",
            name
        ));
    }
    // 確保該 API 的系統映像已安裝（以 system.img 存在為準，目錄存在不算）
    let image_pkg = format!("system-images;android-{};google_apis;x86_64", req.api);
    let image_img = sdk_root()
        .join("system-images")
        .join(format!("android-{}", req.api))
        .join("google_apis")
        .join("x86_64")
        .join("system.img");
    if !image_img.exists() {
        let sdk_arg = format!("--sdk_root={}", sdk_root().display());
        run_cmd_timeout(&sdkmanager_bat().to_string_lossy(), &[&sdk_arg, &image_pkg], 3600)
            .map_err(|e| format!("系統映像下載失敗，請檢查網路後重試。\n{}", e))?;
        if !image_img.exists() {
            return Err("系統映像下載後驗證失敗，請重試建立。".to_string());
        }
    }
    let create_result = run_cmd_in_timeout(
        &avdmanager_bat().to_string_lossy(),
        &["create", "avd", "-n", &name, "-k", &image_pkg],
        Some("no\n"),
        180,
    );
    if let Err(e) = create_result {
        cleanup_avd_files(&name);
        return Err(format!("建立實例失敗（半成品已清理）：\n{}", e));
    }
    let avd_dir = avd_dir_path(&name);
    if let Err(e) = patch_config(
        &avd_dir,
        &[
            ("hw.lcd.width", req.width.to_string()),
            ("hw.lcd.height", req.height.to_string()),
            ("hw.lcd.density", req.dpi.to_string()),
            ("hw.ramSize", req.ram_mb.to_string()),
            ("hw.cpu.ncore", req.cores.to_string()),
            ("hw.gpu.enabled", "yes".to_string()),
            ("hw.gpu.mode", "auto".to_string()),
            ("hw.keyboard", "yes".to_string()),
            ("fastboot.forceColdBoot", "no".to_string()),
        ],
    ) {
        cleanup_avd_files(&name);
        return Err(format!("寫入實例規格失敗（半成品已清理）：{}", e));
    }
    if !avd_ini_path(&name).exists() {
        cleanup_avd_files(&name);
        return Err("建立實例後驗證失敗（半成品已清理），請重試。".to_string());
    }
    Ok(format!("實例 {} 建立完成。", name))
}

#[tauri::command]
async fn create_instance(req: CreateReq) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || create_instance_inner(req))
        .await
        .map_err(|e| e.to_string())?
}

// ---------- gRPC 串流嵌入（v0.3.0） ----------

// 嵌入啟動實例的 gRPC port（一般啟動不記錄，預覽走 adb fallback）。
static GRPC_PORTS: std::sync::Mutex<Option<HashMap<String, u16>>> =
    std::sync::Mutex::new(None);
// 已連線 client 快取（channel clone 便宜，輸入轉發免逐次重連）。
static GRPC_CLIENTS: std::sync::Mutex<
    Option<HashMap<String, EmulatorControllerClient<tonic::transport::Channel>>>,
> = std::sync::Mutex::new(None);

struct StreamCtl {
    name: String,
    stop: Arc<AtomicBool>,
}
static PREVIEW_STREAM: std::sync::Mutex<Option<StreamCtl>> = std::sync::Mutex::new(None);

fn grpc_port_of(name: &str) -> Option<u16> {
    if let Ok(guard) = GRPC_PORTS.lock() {
        if let Some(map) = guard.as_ref() {
            return map.get(name).copied();
        }
    }
    None
}

fn set_grpc_port(name: &str, port: Option<u16>) {
    if let Ok(mut guard) = GRPC_PORTS.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        match port {
            Some(p) => {
                map.insert(name.to_string(), p);
            }
            None => {
                map.remove(name);
            }
        }
    }
    if port.is_none() {
        if let Ok(mut guard) = GRPC_CLIENTS.lock() {
            if let Some(map) = guard.as_mut() {
                map.remove(name);
            }
        }
    }
}

/// 挑一個空閒的本機 port 給 -grpc（綁定後立即釋放，競態機率低；
/// 若被占用模擬器啟動 log 會顯示，串流連不上會自動 fallback adb 預覽）。
fn pick_free_port() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    drop(listener);
    Some(port)
}

fn stop_preview_stream_inner() {
    if let Ok(mut guard) = PREVIEW_STREAM.lock() {
        if let Some(ctl) = guard.take() {
            ctl.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn stop_stream_if(name: &str) {
    if let Ok(mut guard) = PREVIEW_STREAM.lock() {
        let matches = match guard.as_ref() {
            Some(ctl) => ctl.name == name,
            None => false,
        };
        if matches {
            if let Some(ctl) = guard.take() {
                ctl.stop.store(true, Ordering::SeqCst);
            }
        }
    }
}

async fn grpc_client(
    name: &str,
) -> Result<EmulatorControllerClient<tonic::transport::Channel>, String> {
    if let Ok(guard) = GRPC_CLIENTS.lock() {
        if let Some(map) = guard.as_ref() {
            if let Some(client) = map.get(name) {
                return Ok(client.clone());
            }
        }
    }
    let port = grpc_port_of(name)
        .ok_or_else(|| format!("實例 {} 不是嵌入啟動（無 gRPC 通道）。", name))?;
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", port))
        .map_err(|e| format!("gRPC 位址錯誤：{}", e))?
        .connect_timeout(Duration::from_secs(3));
    let channel = endpoint
        .connect()
        .await
        .map_err(|e| format!("gRPC 連線失敗（port {}）：{}", port, e))?;
    // clear 檔 1080 寬 RGBA 單幀可達 10MB，預設 4MB 上限不夠，放寬到 32MB。
    let client = EmulatorControllerClient::new(channel).max_decoding_message_size(32 * 1024 * 1024);
    if let Ok(mut guard) = GRPC_CLIENTS.lock() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert(name.to_string(), client.clone());
    }
    Ok(client)
}

fn invalidate_grpc_client(name: &str) {
    if let Ok(mut guard) = GRPC_CLIENTS.lock() {
        if let Some(map) = guard.as_mut() {
            map.remove(name);
        }
    }
}

/// 裝置解析度：先讀 AVD config.ini（免 adb），讀不到回 None 交 fallback 處理。
fn device_size_from_config(name: &str) -> Option<(u32, u32)> {
    let cfg = parse_ini(&avd_dir_path(name).join("config.ini"));
    let w: u32 = cfg.get("hw.lcd.width")?.trim().parse().ok()?;
    let h: u32 = cfg.get("hw.lcd.height")?.trim().parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StreamFrame {
    name: String,
    data_url: String,
    width: u32,
    height: u32,
    seq: u32,
}

#[derive(Serialize, Clone)]
struct StreamStatus {
    name: String,
    state: String,
    message: String,
}

/// RGBA8888（官方註明 bottom-up）翻正後轉 JPEG；失敗回 None 丟棄該幀。
fn encode_rgba_jpeg(data: &[u8], width: u32, height: u32, quality: u8) -> Option<Vec<u8>> {
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if data.len() < expected {
        return None;
    }
    let img = image::RgbaImage::from_raw(width, height, data[..expected].to_vec())?;
    let flipped = image::imageops::flip_vertical(&img);
    let rgb = image::DynamicImage::ImageRgba8(flipped).to_rgb8();
    let mut buf: Vec<u8> = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    encoder.encode_image(&rgb).ok()?;
    if buf.is_empty() {
        return None;
    }
    Some(buf)
}

/// 啟動 gRPC 串流預覽：幀以 Tauri event "preview-frame" 推前端，
/// 狀態以 "preview-stream-status" 通知（connecting/streaming/error）。
/// 背壓：最多約 30 fps 推前端，多餘幀讀掉丟棄只留最新畫面。
/// 斷線自動重連（開機期 gRPC 未就緒也靠此等待），連續失敗逾限回報 error，
/// 前端收到 error 自動切 adb 輪詢 fallback。
#[tauri::command]
async fn start_preview_stream(
    app: AppHandle,
    name: String,
    quality: Option<String>,
) -> Result<String, String> {
    let port = grpc_port_of(&name).ok_or_else(|| {
        format!(
            "實例 {} 不是嵌入啟動（無 gRPC 通道），改用 adb 預覽。",
            name
        )
    })?;
    stop_preview_stream_inner();
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut guard) = PREVIEW_STREAM.lock() {
        *guard = Some(StreamCtl {
            name: name.clone(),
            stop: stop.clone(),
        });
    }
    let (target_w, jpeg_q): (u32, u8) = match quality.as_deref() {
        Some("clear") => (1080, 80),
        _ => (540, 65),
    };
    let task_name = name.clone();
    tauri::async_runtime::spawn(async move {
        let emit_status = |state: &str, message: String| {
            let _ = app.emit(
                "preview-stream-status",
                StreamStatus {
                    name: task_name.clone(),
                    state: state.to_string(),
                    message,
                },
            );
        };
        emit_status("connecting", format!("gRPC 串流連線中（port {}）…", port));
        // 開機期允許較長等待；成功串流過之後斷線只重連有限次。
        let mut failures: u32 = 0;
        let mut ever_streamed = false;
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let attempt: Result<(), String> = async {
                let mut client = grpc_client(&task_name).await?;
                let request = emu::ImageFormat {
                    format: emu::image_format::ImgFormat::Rgba8888 as i32,
                    rotation: None,
                    width: target_w,
                    height: 0,
                    display: 0,
                };
                let mut stream = client
                    .stream_screenshot(tonic::Request::new(request))
                    .await
                    .map_err(|e| format!("streamScreenshot 失敗：{}", e))?
                    .into_inner();
                let mut last_emit = Instant::now()
                    .checked_sub(Duration::from_millis(100))
                    .unwrap_or_else(Instant::now);
                loop {
                    if stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    let next = tokio::time::timeout(Duration::from_secs(10), stream.message())
                        .await
                        .map_err(|_| "串流逾時（10 秒無幀）".to_string())?
                        .map_err(|e| format!("串流中斷：{}", e))?;
                    let frame = match next {
                        Some(f) => f,
                        None => return Err("串流已結束（實例可能已停止）".to_string()),
                    };
                    if frame.image.is_empty() {
                        // 顯示未啟用時官方送空幀等待，不算錯誤。
                        continue;
                    }
                    if !ever_streamed {
                        ever_streamed = true;
                        emit_status("streaming", "gRPC 串流中".to_string());
                    }
                    // 背壓：推前端上限約 30 fps，間隔內的幀丟棄。
                    if last_emit.elapsed() < Duration::from_millis(33) {
                        continue;
                    }
                    let (fw, fh) = match frame.format.as_ref() {
                        Some(f) if f.width > 0 && f.height > 0 => (f.width, f.height),
                        _ => (frame.width, frame.height),
                    };
                    if fw == 0 || fh == 0 {
                        continue;
                    }
                    let jpeg = match encode_rgba_jpeg(&frame.image, fw, fh, jpeg_q) {
                        Some(j) => j,
                        None => continue,
                    };
                    last_emit = Instant::now();
                    let _ = app.emit(
                        "preview-frame",
                        StreamFrame {
                            name: task_name.clone(),
                            data_url: format!(
                                "data:image/jpeg;base64,{}",
                                base64_encode(&jpeg)
                            ),
                            width: fw,
                            height: fh,
                            seq: frame.seq,
                        },
                    );
                }
            }
            .await;
            if stop.load(Ordering::SeqCst) {
                return;
            }
            if let Err(e) = attempt {
                invalidate_grpc_client(&task_name);
                failures += 1;
                let limit = if ever_streamed { 10 } else { 90 };
                if failures >= limit {
                    emit_status(
                        "error",
                        format!("gRPC 串流失敗（{}），改用 adb 預覽 fallback。", e),
                    );
                    stop_stream_if(&task_name);
                    return;
                }
                emit_status(
                    "connecting",
                    format!("gRPC 串流重連中（第 {} 次）：{}", failures, e),
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    });
    Ok(format!("實例 {} gRPC 串流預覽啟動中。", name))
}

#[tauri::command]
async fn stop_preview_stream() -> Result<(), String> {
    stop_preview_stream_inner();
    Ok(())
}

fn start_instance_inner(name: String, embedded: bool) -> Result<String, String> {
    if !emulator_exe().exists() {
        return Err("尚未安裝模擬器引擎，請先完成首次安裝。".to_string());
    }
    if !avd_ini_path(&name).exists() {
        return Err(format!("找不到實例「{}」，清單可能已變更，請重新整理。", name));
    }
    if running_map().contains_key(&name) {
        return Err(format!("實例 {} 已在執行中，不重複啟動。", name));
    }
    // 舊實例補上實體鍵盤支援（hw.keyboard），啟動前寫入設定。
    let _ = patch_config(&avd_dir_path(&name), &[("hw.keyboard", "yes".to_string())]);
    // 啟動輸出寫入 log 檔，立即閃退時能回報真正原因，不假成功。
    let log_dir = app_root().join("logs");
    let _ = fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(format!("emulator-{}.log", name));
    let log_file = fs::File::create(&log_path).ok();
    let mut cmd = base_command(&emulator_exe().to_string_lossy());
    // 不強制 -accel on：加速未就緒時讓官方引擎自行降級並在訊息中警告。
    cmd.args(["-avd", &name, "-no-boot-anim"]);
    let mut grpc_port: Option<u16> = None;
    if embedded {
        // 嵌入模式（v0.3.0）：-qt-hide-window 隱藏官方視窗但保留顯示管線
        // （-no-window 會讓 streamScreenshot 只送空幀），-grpc 開串流通道。
        // 明確指定 port 時 loopback 免 JWT 驗證（官方行為）。
        grpc_port = pick_free_port();
        cmd.args(["-qt-hide-window", "-gpu", "host"]);
        if let Some(port) = grpc_port {
            cmd.args(["-grpc", &port.to_string()]);
        }
    }
    match log_file {
        Some(f) => {
            if let Ok(f2) = f.try_clone() {
                cmd.stdout(Stdio::from(f)).stderr(Stdio::from(f2));
            } else {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        None => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("啟動失敗：{}", e))?;
    // 等 4 秒確認程序沒有立即退出（鎖定、加速、映像損壞等常見原因）
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(500));
        match child.try_wait() {
            Ok(Some(status)) => {
                set_grpc_port(&name, None);
                let tail = fs::read_to_string(&log_path)
                    .map(|t| tail_text(&t, 800))
                    .unwrap_or_default();
                return Err(format!(
                    "實例 {} 啟動後立即結束（{}）。常見原因：同一實例被其他程式鎖定、硬體加速未就緒、系統映像損壞。\n{}",
                    name, status, tail
                ));
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
    // 記錄 gRPC port 供串流/輸入轉發；一般啟動清除舊記錄。
    set_grpc_port(&name, grpc_port);
    let (_, accel_ok) = accel_status();
    if accel_ok {
        Ok(format!("實例 {} 啟動中，開機約需 30–90 秒。", name))
    } else {
        Ok(format!(
            "實例 {} 啟動中，但硬體加速未就緒，速度會明顯變慢；建議依上方引導開啟 WHPX 與 BIOS 虛擬化。",
            name
        ))
    }
}

#[tauri::command]
async fn start_instance(name: String, embedded: Option<bool>) -> Result<String, String> {
    let embedded = embedded.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || start_instance_inner(name, embedded))
        .await
        .map_err(|e| e.to_string())?
}

/// 停止實例並等程序真的結束；回傳是否已確認停止。
fn stop_instance_inner(name: &str) -> Result<String, String> {
    // 先停串流與清 gRPC 記錄，避免串流重連迴圈對已停止實例空轉。
    stop_stream_if(name);
    set_grpc_port(name, None);
    let running = running_map();
    let serial = match running.get(name) {
        Some(s) if !s.is_empty() => s.clone(),
        Some(_) => {
            return Err(format!(
                "實例 {} 程序在執行但 adb 尚未連上（可能還在開機），請稍候再試，或直接關閉模擬器視窗。",
                name
            ))
        }
        None => return Err(format!("實例 {} 目前沒有在執行。", name)),
    };
    run_cmd_timeout(&adb_exe().to_string_lossy(), &["-s", &serial, "emu", "kill"], 30)?;
    for _ in 0..15 {
        std::thread::sleep(Duration::from_secs(1));
        if !running_map().contains_key(name) {
            return Ok(format!("實例 {} 已停止。", name));
        }
    }
    Err(format!(
        "已送出停止指令，但實例 {} 程序仍在執行，請直接關閉模擬器視窗後再操作。",
        name
    ))
}

#[tauri::command]
async fn stop_instance(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || stop_instance_inner(&name))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_instance(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if !avd_ini_path(&name).exists() && !avd_dir_path(&name).exists() {
            return Err(format!("找不到實例「{}」，可能已刪除。", name));
        }
        // 安全順序：執行中先停止並確認程序結束，停不下來就中止刪除，絕不刪執行中實例。
        if running_map().contains_key(&name) {
            stop_instance_inner(&name)
                .map_err(|e| format!("刪除中止：{}\n請先停止實例再刪除。", e))?;
        }
        let delete_result = run_cmd_timeout(
            &avdmanager_bat().to_string_lossy(),
            &["delete", "avd", "-n", &name],
            120,
        );
        if avd_ini_path(&name).exists() || avd_dir_path(&name).exists() {
            // avdmanager 失敗或殘留時手動清理並驗證
            cleanup_avd_files(&name);
        }
        if avd_ini_path(&name).exists() || avd_dir_path(&name).exists() {
            let detail = delete_result.err().unwrap_or_default();
            return Err(format!(
                "實例 {} 刪除未完成（檔案可能被占用），請關閉相關視窗後重試。\n{}",
                name, detail
            ));
        }
        Ok(format!("實例 {} 已刪除。", name))
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- APK 安裝與截圖 ----------

/// 選定操作目標實例：無執行中、還在開機、多個執行中都明確回報，不亂選一個。
fn target_instance() -> Result<(String, String), String> {
    let running = running_map();
    let mut ready: Vec<(String, String)> = running
        .into_iter()
        .filter(|(_, serial)| !serial.is_empty())
        .collect();
    ready.sort();
    match ready.len() {
        0 => Err("沒有已開機完成的執行中實例，請先啟動一個實例並等它進桌面。".to_string()),
        1 => match ready.into_iter().next() {
            Some(v) => Ok(v),
            None => Err("沒有執行中的實例，請先啟動一個實例。".to_string()),
        },
        _ => Err(format!(
            "目前有 {} 個實例執行中（{}），為避免裝錯裝置，請先停止其他實例，只留一個再操作。",
            ready.len(),
            ready
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )),
    }
}

fn ensure_booted(serial: &str, name: &str) -> Result<(), String> {
    let out = run_cmd_timeout(
        &adb_exe().to_string_lossy(),
        &["-s", serial, "shell", "getprop", "sys.boot_completed"],
        20,
    )?;
    if out.trim() == "1" {
        Ok(())
    } else {
        Err(format!("實例 {} 還在開機中，請等進桌面後再操作。", name))
    }
}

#[tauri::command]
async fn install_apk(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let file_name = Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        if !path.to_lowercase().ends_with(".apk") {
            return Err(format!("「{}」不是 .apk 檔案，已略過。", file_name));
        }
        let meta = fs::metadata(&path)
            .map_err(|_| format!("找不到檔案「{}」，可能已被移動或刪除。", file_name))?;
        if meta.len() == 0 {
            return Err(format!("「{}」是空檔案，無法安裝。", file_name));
        }
        let (name, serial) = target_instance()?;
        ensure_booted(&serial, &name)?;
        let out = run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "install", "-r", "-g", &path],
            600,
        )?;
        // adb install 偶爾結束碼為 0 但輸出含 Failure，必須檢查 Success 字樣。
        if out.contains("Success") {
            Ok(format!("「{}」已安裝到實例 {}。", file_name, name))
        } else {
            Err(format!(
                "「{}」安裝失敗：{}",
                file_name,
                tail_text(out.trim(), 600)
            ))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Serialize)]
struct ScreenshotResult {
    path: String,
    data_url: String,
}

#[tauri::command]
async fn take_screenshot() -> Result<ScreenshotResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (name, serial) = target_instance()?;
        ensure_booted(&serial, &name)?;
        let dir = app_root().join("screenshots");
        fs::create_dir_all(&dir)
            .map_err(|e| format!("無法建立截圖目錄 {}：{}", dir.display(), e))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let file = dir.join(format!("screenshot-{}.png", stamp));
        let remote = "/sdcard/liuyun-screenshot.png";
        run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "shell", "screencap", "-p", remote],
            30,
        )
        .map_err(|e| format!("截圖失敗（實例 {}）：{}", name, tail_text(&e, 400)))?;
        let pull = run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "pull", remote, &file.to_string_lossy()],
            60,
        );
        let _ = run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "shell", "rm", "-f", remote],
            15,
        );
        pull.map_err(|e| format!("截圖存檔失敗：{}", tail_text(&e, 400)))?;
        let data = fs::read(&file).map_err(|e| format!("讀取截圖檔失敗：{}", e))?;
        // 驗證 PNG 檔頭，避免把錯誤輸出當截圖假成功
        if data.len() < 8 || data[0..4] != [0x89, b'P', b'N', b'G'] {
            let _ = fs::remove_file(&file);
            return Err("截圖內容異常，已刪除壞檔，請等實例進桌面後重試。".to_string());
        }
        Ok(ScreenshotResult {
            path: file.display().to_string(),
            data_url: format!("data:image/png;base64,{}", base64_encode(&data)),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- 第二頁：畫面嵌入預覽、觸控/按鍵轉發、映射 profile、克隆 ----------

/// 執行指令並回傳原始 stdout bytes（screencap PNG 不能經文字轉換）。
fn run_cmd_binary(program: &str, args: &[&str], timeout_secs: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut cmd = base_command(program);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("無法執行 {}：{}", program, e))?;
    let mut out_pipe = child.stdout.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    return Err(format!("{} 執行逾時（超過 {} 秒）。", program, timeout_secs));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("等待 {} 結束失敗：{}", program, e)),
        }
    }
    Ok(out_thread.join().unwrap_or_default())
}

fn serial_of(name: &str) -> Result<String, String> {
    match running_map().get(name) {
        Some(s) if !s.is_empty() => Ok(s.clone()),
        Some(_) => Err(format!("實例 {} 還在開機（adb 尚未連上），請稍候。", name)),
        None => Err(format!("實例 {} 沒有在執行，請先啟動。", name)),
    }
}

// 預覽序號快取：running_map 每查一次要 spawn 兩次 adb（devices＋emu avd name），
// 逐幀查詢是 0.7 fps 的主因之一。快取 30 秒，擷取失敗即失效重查。
static SERIAL_CACHE: std::sync::Mutex<Option<HashMap<String, (String, Instant)>>> =
    std::sync::Mutex::new(None);

fn serial_of_cached(name: &str) -> Result<String, String> {
    if let Ok(mut guard) = SERIAL_CACHE.lock() {
        let cache = guard.get_or_insert_with(HashMap::new);
        if let Some((serial, at)) = cache.get(name) {
            if at.elapsed() < Duration::from_secs(30) {
                return Ok(serial.clone());
            }
        }
    }
    let serial = serial_of(name)?;
    if let Ok(mut guard) = SERIAL_CACHE.lock() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert(name.to_string(), (serial.clone(), Instant::now()));
    }
    Ok(serial)
}

fn invalidate_serial_cache(name: &str) {
    if let Ok(mut guard) = SERIAL_CACHE.lock() {
        if let Some(cache) = guard.as_mut() {
            cache.remove(name);
        }
    }
}

fn screen_size(serial: &str) -> Result<(u32, u32), String> {
    let out = run_cmd_timeout(&adb_exe().to_string_lossy(), &["-s", serial, "shell", "wm", "size"], 15)?;
    // 格式：Physical size: 1080x2400（可能另有 Override size，取最後一行）
    let mut found: Option<(u32, u32)> = None;
    for line in out.lines() {
        if let Some((_, wh)) = line.rsplit_once(": ") {
            if let Some((w, h)) = wh.trim().split_once('x') {
                if let (Ok(w), Ok(h)) = (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
                    found = Some((w, h));
                }
            }
        }
    }
    found.ok_or_else(|| "無法取得實例螢幕尺寸。".to_string())
}

fn ratio_to_px(ratio: f64, total: u32) -> u32 {
    let r = ratio.clamp(0.0, 1.0);
    ((r * total as f64).round() as u32).min(total.saturating_sub(1))
}

#[derive(Serialize)]
struct PreviewFrame {
    data_url: String,
    width: u32,
    height: u32,
}

/// 預覽級畫面（v0.2.1 最佳化）：adb exec-out screencap 單幀 PNG，
/// 後端縮圖轉 JPEG 再回前端，base64 體積大降；序號走快取免逐幀查 adb。
/// quality="smooth"（預設）寬 540／JPEG 65；"clear" 寬 1080／JPEG 80。
/// 仍非 gRPC 串流，介面與 README 誠實標示實際 fps。
/// 擷取端評估：screencap 原始 RGBA（不加 -p）省 guest 端 PNG 編碼，
/// 但傳輸量約 10MB/幀（1080×2400×4）且表頭格式隨版本變，未實機驗證前不採用。
#[tauri::command]
async fn preview_frame(name: String, quality: Option<String>) -> Result<PreviewFrame, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let serial = serial_of_cached(&name)?;
        let data = match run_cmd_binary(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "exec-out", "screencap", "-p"],
            20,
        ) {
            Ok(d) => d,
            Err(e) => {
                invalidate_serial_cache(&name);
                return Err(e);
            }
        };
        if data.len() < 24 || data[0..4] != [0x89, b'P', b'N', b'G'] {
            invalidate_serial_cache(&name);
            return Err("預覽畫面取得失敗（實例可能還在開機），稍後自動重試。".to_string());
        }
        // PNG IHDR：寬高在 bytes 16..24（big-endian）
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        let (max_w, jpeg_q): (u32, u8) = match quality.as_deref() {
            Some("clear") => (1080, 80),
            _ => (540, 65),
        };
        // 縮圖轉 JPEG；解碼/編碼失敗時退回原始 PNG，不假裝成功也不中斷預覽。
        if width > max_w {
            if let Ok(img) = image::load_from_memory(&data) {
                let target_h = ((height as u64 * max_w as u64) / width as u64).max(1) as u32;
                let thumb = img.thumbnail(max_w, target_h);
                let mut buf: Vec<u8> = Vec::new();
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, jpeg_q);
                if encoder.encode_image(&thumb.to_rgb8()).is_ok() && !buf.is_empty() {
                    return Ok(PreviewFrame {
                        data_url: format!("data:image/jpeg;base64,{}", base64_encode(&buf)),
                        width,
                        height,
                    });
                }
            }
        }
        Ok(PreviewFrame {
            data_url: format!("data:image/png;base64,{}", base64_encode(&data)),
            width,
            height,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

// 輸入轉發（v0.3.0）：嵌入實例優先 gRPC sendTouch/sendKey（低延遲），
// 失敗或非嵌入實例 fallback adb input；回傳實際通道 "grpc"/"adb" 供介面標示。

fn touch_event(x: i32, y: i32, pressure: i32) -> emu::TouchEvent {
    emu::TouchEvent {
        touches: vec![emu::Touch {
            x,
            y,
            identifier: 0,
            pressure,
            touch_major: 0,
            touch_minor: 0,
        }],
        display: 0,
    }
}

async fn grpc_tap(name: &str, x_ratio: f64, y_ratio: f64) -> Result<(), String> {
    let (w, h) = device_size_from_config(name)
        .ok_or_else(|| "讀不到實例解析度設定。".to_string())?;
    let x = ratio_to_px(x_ratio, w) as i32;
    let y = ratio_to_px(y_ratio, h) as i32;
    let mut client = grpc_client(name).await?;
    client
        .send_touch(tonic::Request::new(touch_event(x, y, 1024)))
        .await
        .map_err(|e| format!("gRPC sendTouch 失敗：{}", e))?;
    tokio::time::sleep(Duration::from_millis(60)).await;
    client
        .send_touch(tonic::Request::new(touch_event(x, y, 0)))
        .await
        .map_err(|e| format!("gRPC sendTouch 釋放失敗：{}", e))?;
    Ok(())
}

async fn grpc_swipe(
    name: &str,
    x1_ratio: f64,
    y1_ratio: f64,
    x2_ratio: f64,
    y2_ratio: f64,
    duration_ms: u32,
) -> Result<(), String> {
    let (w, h) = device_size_from_config(name)
        .ok_or_else(|| "讀不到實例解析度設定。".to_string())?;
    let (x1, y1) = (ratio_to_px(x1_ratio, w) as i32, ratio_to_px(y1_ratio, h) as i32);
    let (x2, y2) = (ratio_to_px(x2_ratio, w) as i32, ratio_to_px(y2_ratio, h) as i32);
    let dur = duration_ms.clamp(50, 3000) as u64;
    let steps: u64 = (dur / 16).clamp(5, 60);
    let mut client = grpc_client(name).await?;
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let x = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
        let y = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
        client
            .send_touch(tonic::Request::new(touch_event(x, y, 1024)))
            .await
            .map_err(|e| format!("gRPC sendTouch 失敗：{}", e))?;
        if i < steps {
            tokio::time::sleep(Duration::from_millis((dur / steps).max(1))).await;
        }
    }
    client
        .send_touch(tonic::Request::new(touch_event(x2, y2, 0)))
        .await
        .map_err(|e| format!("gRPC sendTouch 釋放失敗：{}", e))?;
    Ok(())
}

/// Android keyevent 代碼 → gRPC KeyboardEvent W3C key；未對應回 None 走 adb。
fn grpc_key_name(code: u32) -> Option<&'static str> {
    match code {
        3 => Some("GoHome"),
        4 => Some("GoBack"),
        19 => Some("ArrowUp"),
        20 => Some("ArrowDown"),
        21 => Some("ArrowLeft"),
        22 => Some("ArrowRight"),
        23 => Some("Enter"),
        26 => Some("Power"),
        61 => Some("Tab"),
        62 => Some(" "),
        66 => Some("Enter"),
        67 => Some("Backspace"),
        82 => Some("ContextMenu"),
        84 => Some("Search"),
        92 => Some("PageUp"),
        93 => Some("PageDown"),
        111 => Some("Escape"),
        112 => Some("Delete"),
        122 => Some("Home"),
        123 => Some("End"),
        187 => Some("AppSwitch"),
        _ => None,
    }
}

async fn grpc_keyevent(name: &str, code: u32) -> Result<(), String> {
    let key = grpc_key_name(code)
        .ok_or_else(|| format!("按鍵代碼 {} 無 gRPC 對應。", code))?;
    let mut client = grpc_client(name).await?;
    let event = emu::KeyboardEvent {
        code_type: emu::keyboard_event::KeyCodeType::Usb as i32,
        event_type: emu::keyboard_event::KeyEventType::Keypress as i32,
        key_code: 0,
        key: key.to_string(),
        text: String::new(),
    };
    client
        .send_key(tonic::Request::new(event))
        .await
        .map_err(|e| format!("gRPC sendKey 失敗：{}", e))?;
    Ok(())
}

#[tauri::command]
async fn send_tap(name: String, x_ratio: f64, y_ratio: f64) -> Result<String, String> {
    if grpc_port_of(&name).is_some() {
        match grpc_tap(&name, x_ratio, y_ratio).await {
            Ok(()) => return Ok("grpc".to_string()),
            Err(_) => invalidate_grpc_client(&name),
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let serial = serial_of(&name)?;
        let (w, h) = screen_size(&serial)?;
        let x = ratio_to_px(x_ratio, w).to_string();
        let y = ratio_to_px(y_ratio, h).to_string();
        run_cmd_timeout(&adb_exe().to_string_lossy(), &["-s", &serial, "shell", "input", "tap", &x, &y], 15)?;
        Ok("adb".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn send_swipe(
    name: String,
    x1_ratio: f64,
    y1_ratio: f64,
    x2_ratio: f64,
    y2_ratio: f64,
    duration_ms: u32,
) -> Result<String, String> {
    if grpc_port_of(&name).is_some() {
        match grpc_swipe(&name, x1_ratio, y1_ratio, x2_ratio, y2_ratio, duration_ms).await {
            Ok(()) => return Ok("grpc".to_string()),
            Err(_) => invalidate_grpc_client(&name),
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let serial = serial_of(&name)?;
        let (w, h) = screen_size(&serial)?;
        let dur = duration_ms.clamp(50, 3000).to_string();
        run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &[
                "-s", &serial, "shell", "input", "swipe",
                &ratio_to_px(x1_ratio, w).to_string(),
                &ratio_to_px(y1_ratio, h).to_string(),
                &ratio_to_px(x2_ratio, w).to_string(),
                &ratio_to_px(y2_ratio, h).to_string(),
                &dur,
            ],
            15,
        )?;
        Ok("adb".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn send_keyevent(name: String, code: u32) -> Result<String, String> {
    if code > 300 {
        return Err("不支援的按鍵代碼。".to_string());
    }
    if grpc_port_of(&name).is_some() {
        match grpc_keyevent(&name, code).await {
            Ok(()) => return Ok("grpc".to_string()),
            Err(_) => invalidate_grpc_client(&name),
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let serial = serial_of(&name)?;
        run_cmd_timeout(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "shell", "input", "keyevent", &code.to_string()],
            15,
        )?;
        Ok("adb".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 映射 profile 存 JSON 檔（%LOCALAPPDATA%\LiuyunEmulator\keymap-profiles.json）。
fn profiles_path() -> PathBuf {
    app_root().join("keymap-profiles.json")
}

#[tauri::command]
async fn load_profiles() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match fs::read_to_string(profiles_path()) {
            Ok(text) => {
                // 驗證是合法 JSON，壞檔回空字串讓前端用預設 profile，不假裝讀到。
                if serde_json::from_str::<serde_json::Value>(&text).is_ok() {
                    Ok(text)
                } else {
                    Ok(String::new())
                }
            }
            Err(_) => Ok(String::new()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_profiles(json: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        serde_json::from_str::<serde_json::Value>(&json)
            .map_err(|e| format!("映射設定格式錯誤，未儲存：{}", e))?;
        if json.len() > 1_000_000 {
            return Err("映射設定過大，未儲存。".to_string());
        }
        fs::create_dir_all(app_root()).map_err(|e| format!("無法建立程式目錄：{}", e))?;
        fs::write(profiles_path(), &json).map_err(|e| format!("儲存映射設定失敗：{}", e))?;
        Ok("映射設定已儲存。".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("建立目錄失敗：{}", e))?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // 跳過鎖定檔與快照（快照含舊實例狀態，克隆應冷開機）
        if name.ends_with(".lock") || name == "snapshots" || name == "multiinstance.lock" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("複製 {} 失敗：{}", name, e))?;
        }
    }
    Ok(())
}

#[tauri::command]
async fn clone_instance(name: String, new_name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let new_name = new_name.trim().to_string();
        if new_name.is_empty()
            || new_name.len() > 64
            || !new_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err("新實例名稱只能用英文、數字、底線與連字號（最長 64 字）。".to_string());
        }
        if !avd_ini_path(&name).exists() {
            return Err(format!("找不到實例「{}」。", name));
        }
        if avd_ini_path(&new_name).exists() || avd_dir_path(&new_name).exists() {
            return Err(format!("實例名稱「{}」已存在，請換一個名稱。", new_name));
        }
        if running_map().contains_key(&name) {
            return Err(format!("實例 {} 執行中，請先停止再克隆（避免複製到寫入中的資料）。", name));
        }
        let src_dir = avd_dir_path(&name);
        let dst_dir = avd_dir_path(&new_name);
        if let Err(e) = copy_dir_recursive(&src_dir, &dst_dir) {
            let _ = fs::remove_dir_all(&dst_dir);
            return Err(format!("克隆失敗（半成品已清理）：{}", e));
        }
        // 新 ini 指向新目錄；config 內顯示名同步改名
        let ini_text = format!(
            "avd.ini.encoding=UTF-8\npath={}\npath.rel=avd/{}.avd\ntarget=android-34\n",
            dst_dir.display(),
            new_name
        );
        // target 以原 ini 為準，避免 API 版本寫錯
        let orig_ini = parse_ini(&avd_ini_path(&name));
        let target = orig_ini.get("target").cloned().unwrap_or_else(|| "android-34".to_string());
        let ini_text = ini_text.replace("target=android-34", &format!("target={}", target));
        if let Err(e) = fs::write(avd_ini_path(&new_name), ini_text) {
            cleanup_avd_files(&new_name);
            return Err(format!("克隆失敗（半成品已清理）：{}", e));
        }
        let _ = patch_config(&dst_dir, &[("avd.ini.displayname", new_name.clone())]);
        Ok(format!("已克隆實例 {} → {}（快照未複製，首次冷開機）。", name, new_name))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://")
        || url.chars().any(|c| matches!(c, '"' | '&' | '^' | '%' | '|' | '<' | '>' | ' '))
    {
        return Err("只允許安全的 https 連結。".to_string());
    }
    base_command("rundll32")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn()
        .map_err(|e| format!("開啟連結失敗：{}", e))?;
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            check_environment,
            setup_sdk,
            list_instances,
            create_instance,
            start_instance,
            stop_instance,
            delete_instance,
            install_apk,
            take_screenshot,
            preview_frame,
            start_preview_stream,
            stop_preview_stream,
            send_tap,
            send_swipe,
            send_keyevent,
            load_profiles,
            save_profiles,
            clone_instance,
            open_url
        ])
        .run(tauri::generate_context!())
        .expect("流雲模擬器啟動失敗");
}
