"use strict";
// 流雲模擬器前端：第一頁實例管理＋第二頁畫面嵌入（v0.3.0 gRPC 串流，adb fallback）/鍵鼠映射/克隆
const invoke = window.__TAURI__ && window.__TAURI__.core.invoke;
const listen = window.__TAURI__ && window.__TAURI__.event.listen;

const $ = (id) => document.getElementById(id);
const msgLog = $("msgLog");

function logMsg(text) {
  const time = new Date().toLocaleTimeString("zh-TW", { hour12: false });
  // 訊息上限 200 行，避免長時間使用後介面卡頓
  const lines = (`[${time}] ${text}\n` + msgLog.textContent).split("\n");
  msgLog.textContent = lines.slice(0, 200).join("\n");
}

if (!invoke || !listen) {
  logMsg("程式核心未載入，請關閉後重新開啟流雲模擬器。");
  throw new Error("Tauri API unavailable");
}

function setChip(id, ok, okText, badText) {
  const el = $(id);
  el.textContent = ok ? okText : badText;
  el.className = "chip " + (ok ? "chip-ok" : "chip-bad");
}

let envRefreshing = false;
async function refreshEnv() {
  if (envRefreshing) return null;
  envRefreshing = true;
  try {
    const env = await invoke("check_environment");
    setChip("chipSdk", env.emulator_ready && env.adb_ready && env.cmdline_ready, "SDK 就緒", "SDK 未完整安裝");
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
  } finally {
    envRefreshing = false;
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

let instancesRefreshing = false;
let lastInstanceSignature = null;
const busyInstances = new Set();

async function refreshInstances() {
  if (instancesRefreshing) return;
  instancesRefreshing = true;
  const grid = $("instanceGrid");
  try {
    const list = await invoke("list_instances");
    syncPreviewOptions(list);
    // 內容沒變就不重繪，避免每 8 秒刷新閃爍、按鈕失焦
    const signature = JSON.stringify(list) + "|" + [...busyInstances].sort().join(",");
    if (signature === lastInstanceSignature) return;
    lastInstanceSignature = signature;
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
        b.textContent = busyInstances.has(inst.name) ? "處理中…" : text;
        b.disabled = busyInstances.has(inst.name);
        b.addEventListener("click", fn);
        return b;
      };
      if (inst.running) {
        actions.appendChild(mkBtn("停止", "btn-ghost", () => act("stop_instance", inst.name)));
        actions.appendChild(mkBtn("顯示預覽", "btn-ghost", () => showPreview(inst.name)));
      } else {
        actions.appendChild(mkBtn("啟動", "btn-primary", () => act("start_instance", inst.name)));
        actions.appendChild(mkBtn("嵌入啟動", "btn-ghost", () => startEmbedded(inst.name)));
        actions.appendChild(mkBtn("克隆", "btn-ghost", () => cloneInstance(inst.name)));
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
    lastInstanceSignature = null;
    grid.innerHTML = '<p class="empty">讀取實例失敗，請按重新檢查。</p>';
    logMsg("讀取實例失敗：" + e);
  } finally {
    instancesRefreshing = false;
  }
}

async function act(command, name) {
  if (busyInstances.has(name)) return;
  // 停止/刪除正在預覽的實例時先停預覽，避免串流重連與 fallback 空轉。
  if ((command === "stop_instance" || command === "delete_instance") && previewName === name) {
    stopPreview();
  }
  busyInstances.add(name);
  lastInstanceSignature = null;
  refreshInstances();
  try {
    logMsg(await invoke(command, { name }));
  } catch (e) {
    logMsg("操作失敗：" + e);
  } finally {
    busyInstances.delete(name);
    lastInstanceSignature = null;
    setTimeout(refreshInstances, 800);
  }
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
  const lines = (logEl.textContent + event.payload + "\n").split("\n");
  logEl.textContent = lines.slice(-300).join("\n");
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
let screenshotBusy = false;
$("btnScreenshot").addEventListener("click", async () => {
  if (screenshotBusy) return;
  screenshotBusy = true;
  const btn = $("btnScreenshot");
  btn.disabled = true;
  btn.textContent = "截圖中…";
  try {
    const shot = await invoke("take_screenshot");
    $("shotCard").hidden = false;
    $("shotPath").textContent = "已存檔：" + shot.path;
    $("shotImg").src = shot.data_url;
    logMsg("截圖完成：" + shot.path);
  } catch (e) {
    logMsg("截圖失敗：" + e);
  } finally {
    screenshotBusy = false;
    btn.disabled = false;
    btn.textContent = "截圖";
  }
});

// APK 拖放（Tauri 視窗拖放事件）：逐檔回報，最後彙總成功/失敗數
let installing = false;
listen("tauri://drag-enter", () => document.body.classList.add("dragging"));
listen("tauri://drag-leave", () => document.body.classList.remove("dragging"));
listen("tauri://drag-drop", async (event) => {
  document.body.classList.remove("dragging");
  const paths = (event.payload && event.payload.paths) || [];
  if (!paths.length) return;
  if (installing) {
    logMsg("上一批 APK 還在安裝中，請等完成後再拖放。");
    return;
  }
  installing = true;
  let okCount = 0;
  let failCount = 0;
  try {
    for (const path of paths) {
      const fileName = path.split(/[\\/]/).pop() || path;
      if (!path.toLowerCase().endsWith(".apk")) {
        failCount += 1;
        logMsg(`略過「${fileName}」：不是 .apk 檔案。`);
        continue;
      }
      try {
        logMsg(`安裝中：「${fileName}」…`);
        logMsg(await invoke("install_apk", { path }));
        okCount += 1;
      } catch (e) {
        failCount += 1;
        logMsg(`「${fileName}」安裝失敗：` + e);
      }
    }
    if (paths.length > 1) {
      logMsg(`拖放安裝彙總：成功 ${okCount} 個、失敗/略過 ${failCount} 個。`);
    }
  } finally {
    installing = false;
  }
});

$("btnRefreshEnv").addEventListener("click", async () => {
  const btn = $("btnRefreshEnv");
  btn.disabled = true;
  btn.textContent = "檢查中…";
  try {
    await refreshEnv();
    lastInstanceSignature = null;
    await refreshInstances();
    logMsg("環境與實例已重新檢查。");
  } finally {
    btn.disabled = false;
    btn.textContent = "重新檢查";
  }
});

// ---------- 第二頁：畫面嵌入（v0.3.0 gRPC 串流優先，adb 輪詢 fallback）＋鍵鼠映射 ----------

let previewName = "";
let previewTimer = null; // 非 null 表示預覽啟動中（串流或 adb 輪詢）
let previewGen = 0; // 世代號：切換/停止時讓舊迴圈自行結束
let previewFrames = 0;
let previewFpsAt = Date.now();
let previewMode = ""; // "stream"（gRPC 串流級）或 "poll"（adb 預覽 fallback）
let lastRouteLogAt = 0;

// 輸入通道標示：gRPC 正常不吵，fallback adb 時節流提示。
function noteRoute(route) {
  if (route !== "adb") return;
  const now = Date.now();
  if (now - lastRouteLogAt < 10000) return;
  lastRouteLogAt = now;
  logMsg("輸入轉發改用 adb（gRPC 不可用或非嵌入實例），延遲較高。");
}

function countPreviewFrame() {
  previewFrames += 1;
  const now = Date.now();
  if (now - previewFpsAt >= 2000) {
    const fps = (previewFrames * 1000 / (now - previewFpsAt)).toFixed(1);
    const label = previewMode === "stream" ? "gRPC 串流" : "adb 預覽 fallback";
    $("previewFps").textContent = `約 ${fps} fps（${label}）`;
    previewFrames = 0;
    previewFpsAt = now;
  }
}

// gRPC 串流幀與狀態（後端 event 推送）
listen("preview-frame", (event) => {
  const frame = event.payload;
  if (!frame || frame.name !== previewName || previewMode !== "stream") return;
  const img = $("previewImg");
  img.src = frame.dataUrl;
  img.hidden = false;
  $("previewEmpty").hidden = true;
  setPreviewChip(`串流中：${previewName}（${frame.width}×${frame.height}）`, true);
  countPreviewFrame();
  renderMarkers();
});
listen("preview-stream-status", (event) => {
  const st = event.payload;
  if (!st || st.name !== previewName || previewMode !== "stream") return;
  if (st.state === "error") {
    logMsg(st.message);
    // 串流失敗自動切 adb 輪詢 fallback，畫面不中斷。
    previewMode = "poll";
    previewGen += 1;
    previewFrames = 0;
    previewFpsAt = Date.now();
    previewLoop(previewGen);
  } else {
    setPreviewChip(st.message, st.state === "streaming");
  }
});

function syncPreviewOptions(list) {
  const sel = $("previewInstance");
  const current = sel.value;
  const running = list.filter((i) => i.running).map((i) => i.name);
  const names = running.length ? running : list.map((i) => i.name);
  const signature = names.join(",");
  if (sel.dataset.signature === signature) return;
  sel.dataset.signature = signature;
  sel.innerHTML = "";
  for (const n of names) {
    const opt = document.createElement("option");
    opt.value = n;
    opt.textContent = n + (running.includes(n) ? "（執行中）" : "");
    sel.appendChild(opt);
  }
  if (names.includes(current)) sel.value = current;
  else if (previewName && names.includes(previewName)) sel.value = previewName;
}

async function startEmbedded(name) {
  if (busyInstances.has(name)) return;
  busyInstances.add(name);
  lastInstanceSignature = null;
  refreshInstances();
  try {
    logMsg(await invoke("start_instance", { name, embedded: true }));
    showPreview(name);
  } catch (e) {
    logMsg("嵌入啟動失敗：" + e);
  } finally {
    busyInstances.delete(name);
    lastInstanceSignature = null;
    setTimeout(refreshInstances, 800);
  }
}

async function cloneInstance(name) {
  const newName = prompt(`克隆實例「${name}」，新名稱（英文/數字/底線）：`, name + "_copy");
  if (!newName) return;
  try {
    logMsg("克隆中，實例資料大時需一些時間…");
    logMsg(await invoke("clone_instance", { name, newName: newName.trim() }));
  } catch (e) {
    logMsg("克隆失敗：" + e);
  } finally {
    lastInstanceSignature = null;
    refreshInstances();
  }
}

function setPreviewChip(text, ok) {
  const chip = $("previewChip");
  chip.textContent = text;
  chip.className = "chip " + (ok ? "chip-ok" : "chip-unknown");
}

// adb 輪詢 fallback 迴圈（非嵌入實例或串流失敗時）：
// 擷取完成立即請求下一幀，fps 統計維持真實幀數。錯誤時退避 800ms 再試。
async function previewLoop(gen) {
  while (gen === previewGen && previewName && previewMode === "poll") {
    try {
      const frame = await invoke("preview_frame", {
        name: previewName,
        quality: $("previewQuality").value,
      });
      if (gen !== previewGen) return;
      const img = $("previewImg");
      img.src = frame.data_url;
      img.hidden = false;
      $("previewEmpty").hidden = true;
      setPreviewChip(`adb 預覽：${previewName}（${frame.width}×${frame.height}）`, true);
      countPreviewFrame();
      renderMarkers();
    } catch (e) {
      if (gen !== previewGen) return;
      setPreviewChip("預覽等待中：" + previewName, false);
      $("previewFps").textContent = String(e);
      await new Promise((r) => setTimeout(r, 800));
    }
  }
}

async function showPreview(name) {
  previewName = name;
  const sel = $("previewInstance");
  if ([...sel.options].some((o) => o.value === name)) sel.value = name;
  $("btnPreviewToggle").textContent = "停止預覽";
  previewFrames = 0;
  previewFpsAt = Date.now();
  previewGen += 1;
  const gen = previewGen;
  previewTimer = true;
  $("embedCard").scrollIntoView({ behavior: "smooth", block: "start" });
  // 優先 gRPC 串流；非嵌入實例後端會拒絕，改 adb 輪詢 fallback。
  try {
    await invoke("start_preview_stream", { name, quality: $("previewQuality").value });
    if (gen !== previewGen) return;
    previewMode = "stream";
    setPreviewChip("gRPC 串流連線中：" + name, false);
  } catch (e) {
    if (gen !== previewGen) return;
    logMsg(String(e));
    previewMode = "poll";
    previewLoop(gen);
  }
}

function stopPreview() {
  previewName = "";
  previewMode = "";
  previewGen += 1;
  previewTimer = null;
  invoke("stop_preview_stream").catch(() => {});
  $("btnPreviewToggle").textContent = "顯示預覽";
  setPreviewChip("預覽未啟動", false);
  $("previewFps").textContent = "";
}

$("btnPreviewToggle").addEventListener("click", () => {
  if (previewTimer) {
    stopPreview();
    return;
  }
  const name = $("previewInstance").value;
  if (!name) {
    logMsg("尚無實例可預覽，請先建立並啟動實例。");
    return;
  }
  showPreview(name);
});
$("previewInstance").addEventListener("change", (e) => {
  if (previewTimer) showPreview(e.target.value);
});
$("previewQuality").addEventListener("change", () => {
  // 畫質影響串流請求寬度，預覽中切換需重啟串流。
  if (previewTimer && previewName) showPreview(previewName);
});

// 滑鼠觸控：短按=點按，拖曳=滑動；座標以比例傳後端依解析度換算。
let pointerStart = null;
let armingPoint = false; // 新增點按映射時，下一次點預覽定座標
function previewRatio(event) {
  const rect = $("previewImg").getBoundingClientRect();
  if (!rect.width || !rect.height) return null;
  return {
    x: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)),
    y: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)),
  };
}
$("previewBox").addEventListener("pointerdown", (event) => {
  $("previewBox").focus();
  const p = previewRatio(event);
  if (!p) return;
  if (armingPoint) {
    pendingPoint = p;
    armingPoint = false;
    $("mapHint").textContent = `座標已定：${Math.round(p.x * 100)}%, ${Math.round(p.y * 100)}%，按「加入映射」完成。`;
    renderMarkers();
    return;
  }
  pointerStart = { ...p, at: Date.now() };
});
$("previewBox").addEventListener("pointerup", async (event) => {
  if (!pointerStart || !previewName) return;
  const start = pointerStart;
  pointerStart = null;
  const end = previewRatio(event);
  if (!end) return;
  const dist = Math.hypot(end.x - start.x, end.y - start.y);
  try {
    if (dist < 0.02) {
      noteRoute(await invoke("send_tap", { name: previewName, xRatio: end.x, yRatio: end.y }));
    } else {
      const dur = Math.min(1000, Math.max(100, Date.now() - start.at));
      noteRoute(await invoke("send_swipe", {
        name: previewName, x1Ratio: start.x, y1Ratio: start.y,
        x2Ratio: end.x, y2Ratio: end.y, durationMs: dur,
      }));
    }
  } catch (e) {
    logMsg("觸控轉發失敗：" + e);
  }
});
$("previewBox").addEventListener("focus", () => $("previewBox").classList.add("focused"));
$("previewBox").addEventListener("blur", () => $("previewBox").classList.remove("focused"));

// 鍵鼠映射 profiles（JSON 存後端檔案，座標比例儲存）
const DEFAULT_PROFILES = [{
  name: "通用",
  mappings: [
    { key: "KeyW", action: "swipe-up" },
    { key: "KeyS", action: "swipe-down" },
    { key: "KeyA", action: "swipe-left" },
    { key: "KeyD", action: "swipe-right" },
    { key: "Escape", action: "keyevent", code: 4 },
    { key: "Enter", action: "keyevent", code: 66 },
    { key: "Space", action: "tap", x: 0.5, y: 0.5 },
  ],
}];
let profiles = JSON.parse(JSON.stringify(DEFAULT_PROFILES));
let capturedKey = "";
let pendingPoint = null;

function currentProfile() {
  const name = $("profileSelect").value;
  return profiles.find((p) => p.name === name) || profiles[0];
}
function actionLabel(m) {
  const labels = {
    "tap": `點按 ${Math.round((m.x || 0) * 100)}%, ${Math.round((m.y || 0) * 100)}%`,
    "swipe-up": "滑動上", "swipe-down": "滑動下",
    "swipe-left": "滑動左", "swipe-right": "滑動右",
    "keyevent": "Android 按鍵 " + m.code,
  };
  return labels[m.action] || m.action;
}
function renderProfiles() {
  const sel = $("profileSelect");
  const current = sel.value;
  sel.innerHTML = "";
  for (const p of profiles) {
    const opt = document.createElement("option");
    opt.value = p.name;
    opt.textContent = p.name;
    sel.appendChild(opt);
  }
  if (profiles.some((p) => p.name === current)) sel.value = current;
  renderMappings();
}
function renderMappings() {
  const list = $("mappingList");
  list.innerHTML = "";
  const profile = currentProfile();
  if (!profile || !profile.mappings.length) {
    list.innerHTML = '<p class="empty">此 Profile 尚無映射。</p>';
    renderMarkers();
    return;
  }
  profile.mappings.forEach((m, idx) => {
    const row = document.createElement("div");
    row.className = "mapping-row";
    const text = document.createElement("span");
    const b = document.createElement("b");
    b.textContent = m.key;
    text.append(b, document.createTextNode(" → " + actionLabel(m)));
    const del = document.createElement("button");
    del.type = "button";
    del.className = "btn btn-danger btn-sm";
    del.textContent = "刪除";
    del.addEventListener("click", () => {
      profile.mappings.splice(idx, 1);
      renderMappings();
    });
    row.append(text, del);
    list.appendChild(row);
  });
  renderMarkers();
}
function renderMarkers() {
  const box = $("previewMarkers");
  const img = $("previewImg");
  box.innerHTML = "";
  if (img.hidden) return;
  const boxRect = $("previewBox").getBoundingClientRect();
  const imgRect = img.getBoundingClientRect();
  const profile = currentProfile();
  if (!profile) return;
  for (const m of profile.mappings) {
    if (m.action !== "tap") continue;
    const el = document.createElement("span");
    el.className = "marker";
    el.textContent = m.key.replace("Key", "");
    el.style.left = (imgRect.left - boxRect.left + m.x * imgRect.width) + "px";
    el.style.top = (imgRect.top - boxRect.top + m.y * imgRect.height) + "px";
    box.appendChild(el);
  }
  if (pendingPoint) {
    const el = document.createElement("span");
    el.className = "marker";
    el.textContent = "新座標";
    el.style.left = (imgRect.left - boxRect.left + pendingPoint.x * imgRect.width) + "px";
    el.style.top = (imgRect.top - boxRect.top + pendingPoint.y * imgRect.height) + "px";
    box.appendChild(el);
  }
}

$("profileSelect").addEventListener("change", renderMappings);
$("btnAddProfile").addEventListener("click", () => {
  const name = prompt("新 Profile 名稱：", "遊戲" + (profiles.length + 1));
  if (!name || !name.trim()) return;
  if (profiles.some((p) => p.name === name.trim())) {
    logMsg("Profile 名稱已存在。");
    return;
  }
  profiles.push({ name: name.trim(), mappings: [] });
  renderProfiles();
  $("profileSelect").value = name.trim();
  renderMappings();
});
$("btnSaveProfiles").addEventListener("click", async () => {
  try {
    logMsg(await invoke("save_profiles", { json: JSON.stringify(profiles) }));
  } catch (e) {
    logMsg("儲存映射失敗：" + e);
  }
});
$("btnCaptureKey").addEventListener("click", () => {
  $("mapKeyLabel").textContent = "請按一個鍵…";
  const handler = (event) => {
    event.preventDefault();
    capturedKey = event.code;
    $("mapKeyLabel").textContent = capturedKey;
    window.removeEventListener("keydown", handler, true);
  };
  window.addEventListener("keydown", handler, true);
});
$("mapAction").addEventListener("change", (e) => {
  if (e.target.value === "tap") {
    armingPoint = true;
    $("mapHint").textContent = "點一下預覽畫面定座標（先顯示預覽才有畫面可點）。";
  } else {
    armingPoint = false;
    $("mapHint").textContent = "";
  }
});
$("btnAddMapping").addEventListener("click", () => {
  if (!capturedKey) {
    $("mapHint").textContent = "先按「擷取按鍵」選一個鍵。";
    return;
  }
  const action = $("mapAction").value;
  const mapping = { key: capturedKey, action };
  if (action === "tap") {
    if (!pendingPoint) {
      armingPoint = true;
      $("mapHint").textContent = "點一下預覽畫面定座標，再按加入映射。";
      return;
    }
    mapping.x = pendingPoint.x;
    mapping.y = pendingPoint.y;
  }
  if (action === "keyevent") mapping.code = Number($("mapKeyevent").value);
  const profile = currentProfile();
  profile.mappings = profile.mappings.filter((m) => m.key !== capturedKey);
  profile.mappings.push(mapping);
  pendingPoint = null;
  capturedKey = "";
  $("mapKeyLabel").textContent = "未選按鍵";
  $("mapHint").textContent = "已加入，記得按「儲存映射」。";
  renderMappings();
});

const SWIPE_PRESETS = {
  "swipe-up": [0.5, 0.7, 0.5, 0.35],
  "swipe-down": [0.5, 0.35, 0.5, 0.7],
  "swipe-left": [0.75, 0.5, 0.25, 0.5],
  "swipe-right": [0.25, 0.5, 0.75, 0.5],
};
$("previewBox").addEventListener("keydown", async (event) => {
  if (!previewName) return;
  const profile = currentProfile();
  const mapping = profile && profile.mappings.find((m) => m.key === event.code);
  if (!mapping) return;
  event.preventDefault();
  try {
    if (mapping.action === "tap") {
      noteRoute(await invoke("send_tap", { name: previewName, xRatio: mapping.x, yRatio: mapping.y }));
    } else if (SWIPE_PRESETS[mapping.action]) {
      const [x1, y1, x2, y2] = SWIPE_PRESETS[mapping.action];
      noteRoute(await invoke("send_swipe", {
        name: previewName, x1Ratio: x1, y1Ratio: y1, x2Ratio: x2, y2Ratio: y2, durationMs: 250,
      }));
    } else if (mapping.action === "keyevent") {
      noteRoute(await invoke("send_keyevent", { name: previewName, code: mapping.code }));
    }
  } catch (e) {
    logMsg("鍵盤映射轉發失敗：" + e);
  }
});

async function loadProfiles() {
  try {
    const text = await invoke("load_profiles");
    if (text) {
      const parsed = JSON.parse(text);
      if (Array.isArray(parsed) && parsed.length) profiles = parsed;
    }
  } catch (e) {
    logMsg("讀取映射設定失敗，使用預設 Profile：" + e);
  }
  renderProfiles();
}

(async () => {
  await refreshEnv();
  await refreshInstances();
  await loadProfiles();
  setInterval(refreshInstances, 8000);
})();
