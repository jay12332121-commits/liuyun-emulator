// 流雲模擬器 Windows 版 — 第一頁 MVP（實例管理）
// 底層呼叫 Google 官方 Android Emulator / SDK 工具，不內含、不轉散布 SDK 元件：
// 首次啟動經使用者同意授權後，才從 Google 官方下載。
// 注意：本程式碼在 Linux 環境撰寫，未經 Windows 編譯驗證（見 README）。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tauri::{AppHandle, Emitter};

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

fn java_ready() -> bool {
    if bundled_java_home().is_some() {
        return true;
    }
    run_cmd("java", &["-version"]).is_ok()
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

/// 執行並回傳 stdout+stderr；非零結束碼回 Err（附輸出尾段方便判讀）。
fn run_cmd(program: &str, args: &[&str]) -> Result<String, String> {
    run_cmd_in(program, args, None)
}

fn run_cmd_in(program: &str, args: &[&str], stdin_text: Option<&str>) -> Result<String, String> {
    let mut cmd = base_command(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_text.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("無法執行 {}：{}", program, e))?;
    if let Some(text) = stdin_text {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("等待 {} 結束失敗：{}", program, e))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        let tail: String = text.chars().rev().take(1200).collect::<String>()
            .chars().rev().collect();
        Err(format!("{} 執行失敗（{}）：\n{}", program, out.status, tail))
    }
}

fn powershell(script: &str) -> Result<String, String> {
    run_cmd(
        "powershell",
        &["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script],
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

fn env_status() -> EnvStatus {
    let emulator_ready = emulator_exe().exists();
    let adb_ready = adb_exe().exists();
    let cmdline_ready = sdkmanager_bat().exists();
    let (accel_text, accel_ok) = if emulator_ready {
        match run_cmd(&emulator_exe().to_string_lossy(), &["-accel-check"]) {
            Ok(t) => {
                let ok = t.to_lowercase().contains("usable")
                    || t.to_lowercase().contains("installed");
                (t.trim().to_string(), ok)
            }
            Err(e) => (e, false),
        }
    } else {
        ("尚未安裝模擬器引擎".to_string(), false)
    };
    EnvStatus {
        sdk_path: sdk_root().display().to_string(),
        emulator_ready,
        adb_ready,
        cmdline_ready,
        java_ready: java_ready(),
        accel_text,
        accel_ok,
        setup_needed: !(emulator_ready && adb_ready && cmdline_ready),
    }
}

#[tauri::command]
async fn check_environment() -> EnvStatus {
    tauri::async_runtime::spawn_blocking(env_status)
        .await
        .unwrap_or_else(|_| env_status())
}

// ---------- 首次啟動：授權同意後官方下載 ----------

fn log(app: &AppHandle, msg: &str) {
    let _ = app.emit("setup-log", msg.to_string());
}

fn download_and_unzip(app: &AppHandle, url: &str, dest_dir: &Path, label: &str) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let zip = dest_dir.join("download.zip");
    log(app, &format!("下載{}中（官方來源）…", label));
    powershell(&format!(
        "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri '{}' -OutFile {}",
        url,
        ps_quote(&zip)
    ))?;
    log(app, &format!("解壓縮{}中…", label));
    powershell(&format!(
        "Expand-Archive -Force -Path {} -DestinationPath {}",
        ps_quote(&zip),
        ps_quote(dest_dir)
    ))?;
    let _ = fs::remove_file(&zip);
    Ok(())
}

fn run_setup(app: &AppHandle) -> Result<String, String> {
    let root = app_root();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;

    // 1) Java（sdkmanager 需要 JDK/JRE 17）；沒有就從 Adoptium 官方下載 Temurin JRE
    if !java_ready() {
        download_and_unzip(app, TEMURIN_JRE_URL, &root.join("jre"), "Java 執行環境")?;
        if !java_ready() {
            return Err("Java 下載後仍無法執行，請手動安裝 JDK 17 後重試。".to_string());
        }
        log(app, "Java 就緒。");
    }

    // 2) Android cmdline-tools（Google 官方）
    let sdk = sdk_root();
    if !sdkmanager_bat().exists() {
        let tmp = root.join("cmdline-tmp");
        download_and_unzip(app, CMDLINE_TOOLS_URL, &tmp, "Android 命令列工具")?;
        // zip 內為 cmdline-tools/，需放到 <sdk>/cmdline-tools/latest/
        let latest = sdk.join("cmdline-tools").join("latest");
        fs::create_dir_all(&latest).map_err(|e| e.to_string())?;
        powershell(&format!(
            "Copy-Item -Recurse -Force {} {}",
            ps_quote(&tmp.join("cmdline-tools").join("*")),
            ps_quote(&latest)
        ))?;
        let _ = fs::remove_dir_all(&tmp);
        log(app, "命令列工具就緒。");
    }

    // 3) 接受 SDK 授權（使用者已在介面勾選同意，這裡代為回覆 yes）
    log(app, "接受 Android SDK 授權中…");
    let yes = "y\n".repeat(30);
    let sdk_arg = format!("--sdk_root={}", sdk.display());
    let _ = run_cmd_in(
        &sdkmanager_bat().to_string_lossy(),
        &[&sdk_arg, "--licenses"],
        Some(&yes),
    );

    // 4) 安裝元件：platform-tools、emulator、預設系統映像（google_apis，無 Play 商店）
    log(app, "下載模擬器引擎與系統映像中（約 1–2GB，請耐心等候）…");
    run_cmd(
        &sdkmanager_bat().to_string_lossy(),
        &[
            &sdk_arg,
            "platform-tools",
            "emulator",
            "system-images;android-34;google_apis;x86_64",
        ],
    )?;
    log(app, "元件安裝完成。");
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

/// 執行中的模擬器：serial -> AVD 名稱
fn running_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    if !adb_exe().exists() {
        return map;
    }
    if let Ok(out) = run_cmd(&adb_exe().to_string_lossy(), &["devices"]) {
        for line in out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && parts[0].starts_with("emulator-") && parts[1] == "device" {
                let serial = parts[0].to_string();
                if let Ok(name_out) = run_cmd(
                    &adb_exe().to_string_lossy(),
                    &["-s", &serial, "emu", "avd", "name"],
                ) {
                    if let Some(name) = name_out.lines().next() {
                        map.insert(name.trim().to_string(), serial);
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
                    running: !serial.is_empty(),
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
async fn list_instances() -> Vec<Instance> {
    tauri::async_runtime::spawn_blocking(list_instances_inner)
        .await
        .unwrap_or_default()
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
        let prefix = format!("{}=", key);
        let mut found = false;
        for line in lines.iter_mut() {
            if line.starts_with(&prefix) {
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

fn create_instance_inner(req: CreateReq) -> Result<String, String> {
    let name = req.name.trim().to_string();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("實例名稱只能用英文、數字、底線與連字號。".to_string());
    }
    if !avdmanager_bat().exists() {
        return Err("尚未完成首次安裝，請先下載 SDK 元件。".to_string());
    }
    // 確保該 API 的系統映像已安裝
    let image_pkg = format!("system-images;android-{};google_apis;x86_64", req.api);
    let image_dir = sdk_root()
        .join("system-images")
        .join(format!("android-{}", req.api))
        .join("google_apis")
        .join("x86_64");
    if !image_dir.exists() {
        let sdk_arg = format!("--sdk_root={}", sdk_root().display());
        run_cmd(&sdkmanager_bat().to_string_lossy(), &[&sdk_arg, &image_pkg])?;
    }
    run_cmd_in(
        &avdmanager_bat().to_string_lossy(),
        &[
            "create", "avd", "--force", "-n", &name, "-k", &image_pkg,
        ],
        Some("no\n"),
    )?;
    let avd_dir = avd_home().join(format!("{}.avd", name));
    patch_config(
        &avd_dir,
        &[
            ("hw.lcd.width", req.width.to_string()),
            ("hw.lcd.height", req.height.to_string()),
            ("hw.lcd.density", req.dpi.to_string()),
            ("hw.ramSize", req.ram_mb.to_string()),
            ("hw.cpu.ncore", req.cores.to_string()),
            ("hw.gpu.enabled", "yes".to_string()),
            ("hw.gpu.mode", "auto".to_string()),
            ("fastboot.forceColdBoot", "no".to_string()),
        ],
    )?;
    Ok(format!("實例 {} 建立完成。", name))
}

#[tauri::command]
async fn create_instance(req: CreateReq) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || create_instance_inner(req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn start_instance(name: String) -> Result<String, String> {
    if !emulator_exe().exists() {
        return Err("尚未安裝模擬器引擎。".to_string());
    }
    // 官方模擬器視窗（MVP）；gRPC 畫面嵌入列第二頁
    base_command(&emulator_exe().to_string_lossy())
        .args(["-avd", &name, "-no-boot-anim", "-accel", "on"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("啟動失敗：{}", e))?;
    Ok(format!("實例 {} 啟動中，開機約需 30–90 秒。", name))
}

#[tauri::command]
async fn stop_instance(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let running = running_map();
        match running.get(&name) {
            Some(serial) => {
                run_cmd(&adb_exe().to_string_lossy(), &["-s", serial, "emu", "kill"])?;
                Ok(format!("實例 {} 已停止。", name))
            }
            None => Err(format!("實例 {} 目前沒有在執行。", name)),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_instance(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(serial) = running_map().get(&name) {
            let _ = run_cmd(&adb_exe().to_string_lossy(), &["-s", serial, "emu", "kill"]);
        }
        run_cmd(
            &avdmanager_bat().to_string_lossy(),
            &["delete", "avd", "-n", &name],
        )?;
        Ok(format!("實例 {} 已刪除。", name))
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- APK 安裝與截圖 ----------

fn first_running_serial() -> Result<String, String> {
    running_map()
        .values()
        .next()
        .cloned()
        .ok_or_else(|| "沒有執行中的實例，請先啟動一個實例。".to_string())
}

#[tauri::command]
async fn install_apk(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if !path.to_lowercase().ends_with(".apk") {
            return Err("只接受 .apk 檔案。".to_string());
        }
        let serial = first_running_serial()?;
        let out = run_cmd(
            &adb_exe().to_string_lossy(),
            &["-s", &serial, "install", "-r", "-g", &path],
        )?;
        Ok(format!("安裝結果：{}", out.trim()))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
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
        let serial = first_running_serial()?;
        let out = base_command(&adb_exe().to_string_lossy())
            .args(["-s", &serial, "exec-out", "screencap", "-p"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() || out.stdout.is_empty() {
            return Err("截圖失敗，實例可能還在開機中。".to_string());
        }
        let dir = app_root().join("screenshots");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let file = dir.join(format!("screenshot-{}.png", stamp));
        fs::write(&file, &out.stdout).map_err(|e| e.to_string())?;
        Ok(ScreenshotResult {
            path: file.display().to_string(),
            data_url: format!("data:image/png;base64,{}", base64_encode(&out.stdout)),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("只允許 https 連結。".to_string());
    }
    base_command("cmd")
        .args(["/C", "start", "", &url])
        .spawn()
        .map_err(|e| e.to_string())?;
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
            open_url
        ])
        .run(tauri::generate_context!())
        .expect("流雲模擬器啟動失敗");
}
