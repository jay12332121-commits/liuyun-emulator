"use strict";
// 流雲模擬器第一頁前端：呼叫 Rust 後端指令（Tauri withGlobalTauri）
const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);
const msgLog = $("msgLog");

function logMsg(text) {
  const time = new Date().toLocaleTimeString("zh-TW", { hour12: false });
  msgLog.textContent = `[${time}] ${text}\n` + msgLog.textContent;
}

function setChip(id, ok, okText, badText) {
  const el = $(id);
  el.textContent = ok ? okText : badText;
  el.className = "chip " + (ok ? "chip-ok" : "chip-bad");
}

async function refreshEnv() {
  try {
    const env = await invoke("check_environment");
    setChip("chipSdk", env.emulator_ready && env.adb_ready, "SDK 就緒", "SDK 未安裝");
    setChip("chipAccel", env.accel_ok, "硬體加速可用", "加速未就緒");
    setChip("chipJava", env.java_ready, "Java 就緒", "Java 未安裝");
    $("setupCard").hidden = !env.setup_needed;
    const showAccel = env.emulator_ready && !env.accel_ok;
    $("accelCard").hidden = !showAccel;
    if (showAccel) $("accelText").textContent = env.accel_text;
    return env;
  } catch (e) {
    logMsg("環境檢查失敗：" + e);
    return null;
  }
}

function specRow(label, value) {
  const div = document.createElement("div");
  div.textContent = label + "：";
  const b = document.createElement("b");
  b.textContent = value || "—";
  div.appendChild(b);
  return div;
}

async function refreshInstances() {
  const grid = $("instanceGrid");
  try {
    const list = await invoke("list_instances");
    grid.innerHTML = "";
    if (!list.length) {
      grid.innerHTML = '<p class="empty">尚無實例。完成首次安裝後，點「建立實例」建立第一個。</p>';
      return;
    }
    for (const inst of list) {
      const card = document.createElement("div");
      card.className = "instance";
      const head = document.createElement("div");
      head.className = "instance-head";
      const name = document.createElement("span");
      name.className = "instance-name";
      name.textContent = inst.name;
      const status = document.createElement("span");
      status.className = "status " + (inst.running ? "status-run" : "status-stop");
      status.textContent = inst.running ? "執行中" : "已停止";
      head.append(name, status);

      const spec = document.createElement("div");
      spec.className = "spec";
      spec.append(
        specRow("Android API", inst.api),
        specRow("解析度", inst.width && inst.height ? `${inst.width}×${inst.height}` : ""),
        specRow("RAM", inst.ram_mb ? `${inst.ram_mb} MB` : ""),
        specRow("核心", inst.cores)
      );

      const actions = document.createElement("div");
      actions.className = "instance-actions";
      const mkBtn = (text, cls, fn) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "btn btn-sm " + cls;
        b.textContent = text;
        b.addEventListener("click", fn);
        return b;
      };
      if (inst.running) {
        actions.appendChild(mkBtn("停止", "btn-ghost", () => act("stop_instance", inst.name)));
      } else {
        actions.appendChild(mkBtn("啟動", "btn-primary", () => act("start_instance", inst.name)));
      }
      actions.appendChild(mkBtn("刪除", "btn-danger", () => {
        if (confirm(`確定刪除實例「${inst.name}」？資料會一併移除。`)) {
          act("delete_instance", inst.name);
        }
      }));
      card.append(head, spec, actions);
      grid.appendChild(card);
    }
  } catch (e) {
    grid.innerHTML = '<p class="empty">讀取實例失敗。</p>';
    logMsg("讀取實例失敗：" + e);
  }
}

async function act(command, name) {
  try {
    logMsg(await invoke(command, { name }));
  } catch (e) {
    logMsg("操作失敗：" + e);
  }
  setTimeout(refreshInstances, 1500);
}

// 首次安裝
$("agreeLicense").addEventListener("change", (e) => {
  $("btnSetup").disabled = !e.target.checked;
});
$("licenseLink").addEventListener("click", (e) => {
  e.preventDefault();
  invoke("open_url", { url: "https://developer.android.com/studio/terms" }).catch((err) => logMsg(String(err)));
});
$("btnAccelGuide").addEventListener("click", () => {
  invoke("open_url", { url: "https://developer.android.com/studio/run/emulator-acceleration" }).catch((err) => logMsg(String(err)));
});
$("btnSetup").addEventListener("click", async () => {
  const btn = $("btnSetup");
  btn.disabled = true;
  btn.textContent = "下載安裝中…";
  const logEl = $("setupLog");
  logEl.hidden = false;
  logEl.textContent = "";
  try {
    const result = await invoke("setup_sdk", { agreed: $("agreeLicense").checked });
    logEl.textContent += result + "\n";
    logMsg(result);
  } catch (e) {
    logEl.textContent += "失敗：" + e + "\n";
    logMsg("首次安裝失敗：" + e);
  } finally {
    btn.textContent = "開始下載安裝";
    btn.disabled = !$("agreeLicense").checked;
    await refreshEnv();
    await refreshInstances();
  }
});
listen("setup-log", (event) => {
  const logEl = $("setupLog");
  logEl.hidden = false;
  logEl.textContent += event.payload + "\n";
  logEl.scrollTop = logEl.scrollHeight;
});

// 建立實例
$("btnShowCreate").addEventListener("click", () => {
  $("createCard").hidden = false;
  $("fName").focus();
});
$("btnCancelCreate").addEventListener("click", () => {
  $("createCard").hidden = true;
});
$("createForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  const [width, height, dpi] = $("fRes").value.split("x").map(Number);
  const req = {
    name: $("fName").value.trim(),
    api: $("fApi").value,
    width, height, dpi,
    ram_mb: Number($("fRam").value),
    cores: Number($("fCores").value),
  };
  const btn = $("btnCreate");
  btn.disabled = true;
  btn.textContent = "建立中…";
  try {
    logMsg(await invoke("create_instance", { req }));
    $("createCard").hidden = true;
  } catch (err) {
    logMsg("建立失敗：" + err);
  } finally {
    btn.disabled = false;
    btn.textContent = "建立";
    refreshInstances();
  }
});

// 截圖
$("btnScreenshot").addEventListener("click", async () => {
  try {
    const shot = await invoke("take_screenshot");
    $("shotCard").hidden = false;
    $("shotPath").textContent = "已存檔：" + shot.path;
    $("shotImg").src = shot.data_url;
    logMsg("截圖完成：" + shot.path);
  } catch (e) {
    logMsg("截圖失敗：" + e);
  }
});

// APK 拖放（Tauri 視窗拖放事件）
listen("tauri://drag-enter", () => document.body.classList.add("dragging"));
listen("tauri://drag-leave", () => document.body.classList.remove("dragging"));
listen("tauri://drag-drop", async (event) => {
  document.body.classList.remove("dragging");
  const paths = (event.payload && event.payload.paths) || [];
  for (const path of paths) {
    try {
      logMsg("安裝中：" + path);
      logMsg(await invoke("install_apk", { path }));
    } catch (e) {
      logMsg("安裝失敗：" + e);
    }
  }
});

$("btnRefreshEnv").addEventListener("click", async () => {
  await refreshEnv();
  await refreshInstances();
  logMsg("環境與實例已重新檢查。");
});

(async () => {
  await refreshEnv();
  await refreshInstances();
  setInterval(refreshInstances, 8000);
})();
