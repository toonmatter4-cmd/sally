(function () {
  "use strict";

  var tauri = window.__TAURI__;
  var invoke = tauri.core.invoke;
  var listen = tauri.event.listen;

  var folderPath = document.getElementById("folder-path");
  var folderSaveBtn = document.getElementById("folder-save-btn");
  var folderStatus = document.getElementById("folder-status");
  var pairAddr = document.getElementById("pair-addr");
  var pairCode = document.getElementById("pair-code");
  var pairBtn = document.getElementById("pair-btn");
  var wifiAddr = document.getElementById("wifi-addr");
  var wifiConnectBtn = document.getElementById("wifi-connect-btn");
  var wifiStatus = document.getElementById("wifi-status");
  var qualityMode = document.getElementById("quality-mode");
  var customQuality = document.getElementById("custom-quality");
  var customShort = document.getElementById("custom-short");
  var customFps = document.getElementById("custom-fps");
  var customBitrate = document.getElementById("custom-bitrate");
  var qualityApplyBtn = document.getElementById("quality-apply-btn");
  var lookMode = document.getElementById("look-mode");
  var lookCutoff = document.getElementById("look-cutoff");
  var lookCutoffVal = document.getElementById("look-cutoff-val");
  var lookBacking = document.getElementById("look-backing");
  var lookBackingVal = document.getElementById("look-backing-val");
  var lookOpacity = document.getElementById("look-opacity");
  var lookOpacityVal = document.getElementById("look-opacity-val");
  var lookAutoflip = document.getElementById("look-autoflip");
  var trimTop = document.getElementById("trim-top");
  var trimTopVal = document.getElementById("trim-top-val");
  var trimBottom = document.getElementById("trim-bottom");
  var trimBottomVal = document.getElementById("trim-bottom-val");
  var trimLeft = document.getElementById("trim-left");
  var trimLeftVal = document.getElementById("trim-left-val");
  var trimRight = document.getElementById("trim-right");
  var trimRightVal = document.getElementById("trim-right-val");
  var trimResetBtn = document.getElementById("trim-reset-btn");
  var smallerBtn = document.getElementById("smaller-btn");
  var biggerBtn = document.getElementById("bigger-btn");
  var scrollSpeed = document.getElementById("scroll-speed");
  var scrollSpeedVal = document.getElementById("scroll-speed-val");
  var scrollStep = document.getElementById("scroll-step");
  var scrollSide = document.getElementById("scroll-side");
  var scrollReverse = document.getElementById("scroll-reverse");
  var uiFreeze = document.getElementById("ui-freeze");
  var uiStart = document.getElementById("ui-start");
  var uiHide = document.getElementById("ui-hide");
  var uiSide = document.getElementById("ui-side");
  var uiBottom = document.getElementById("ui-bottom");
  var uiHud = document.getElementById("ui-hud");
  var runChecksBtn = document.getElementById("run-checks-btn");
  var checksOut = document.getElementById("checks-out");
  var loadLogsBtn = document.getElementById("load-logs-btn");
  var logsOut = document.getElementById("logs-out");
  var closeBtn = document.getElementById("close-btn");

  runChecksBtn.addEventListener("click", async function () {
    try {
      var items = await invoke("run_checks");
      checksOut.className = "status";
      checksOut.textContent = items
        .map(function (c) {
          return (c.ok ? "[PASS] " : "[FAIL] ") + c.label + " — " + c.detail;
        })
        .join("\n");
    } catch (e) {
      checksOut.className = "status error";
      checksOut.textContent = String(e);
    }
  });

  loadLogsBtn.addEventListener("click", async function () {
    try {
      var entries = await invoke("get_logs");
      logsOut.textContent = entries
        .slice(-40)
        .map(function (e) {
          return e.ts + " " + e.level + " " + e.message + (e.fields ? " [" + e.fields + "]" : "");
        })
        .join("\n");
    } catch (e) {
      logsOut.textContent = String(e);
    }
  });

  function saveUi() {
    invoke("update_ui_settings", {
      ui: {
        showFreezeBtn: uiFreeze.checked,
        showStartBtn: uiStart.checked,
        showHideBtn: uiHide.checked,
        showSideBar: uiSide.checked,
        showBottomBar: uiBottom.checked,
        showHud: uiHud.checked,
      },
    }).catch(function () {});
  }

  [uiFreeze, uiStart, uiHide, uiSide, uiBottom, uiHud].forEach(function (el) {
    el.addEventListener("change", saveUi);
  });

  function saveScroll() {
    scrollSpeedVal.textContent = scrollSpeed.value + "%";
    invoke("update_scroll_settings", {
      scroll: {
        speedPercent: Number(scrollSpeed.value),
        buttonStep: scrollStep.value,
        side: scrollSide.value,
        reverse: scrollReverse.checked,
      },
    }).catch(function () {});
  }

  scrollSpeed.addEventListener("input", saveScroll);
  scrollStep.addEventListener("change", saveScroll);
  scrollSide.addEventListener("change", saveScroll);
  scrollReverse.addEventListener("change", saveScroll);

  function renderStatus(s) {
    if (!s) return;
    if (s.adbPath) {
      folderStatus.className = "status";
      folderStatus.textContent = s.adbVersion + " @ " + s.adbPath;
    } else {
      folderStatus.className = "status";
      folderStatus.textContent = s.message || "adb folder not set";
    }
  }

  async function saveFolder() {
    var pathVal = folderPath.value.trim();
    if (!pathVal) {
      folderStatus.className = "status error";
      folderStatus.textContent = "Enter the path to the extracted scrcpy v5.2 folder.";
      return;
    }
    try {
      var info = await invoke("set_scrcpy_folder", { path: pathVal });
      if (info) {
        folderPath.value = info.folder || pathVal;
        folderStatus.className = "status";
        folderStatus.textContent = info.adbVersion + " @ " + info.adbPath;
      }
    } catch (e) {
      folderStatus.className = "status error";
      folderStatus.textContent = String(e);
    }
  }

  folderSaveBtn.addEventListener("click", saveFolder);
  folderPath.addEventListener("keydown", function (ev) {
    if (ev.key === "Enter") {
      ev.preventDefault();
      saveFolder();
    }
  });

  qualityMode.addEventListener("change", function () {
    customQuality.hidden = qualityMode.value !== "custom";
  });

  function saveLook() {
    lookCutoffVal.textContent = lookCutoff.value + "%";
    lookBackingVal.textContent = lookBacking.value + "%";
    lookOpacityVal.textContent = lookOpacity.value + "%";
    trimTopVal.textContent = trimTop.value + "%";
    trimBottomVal.textContent = trimBottom.value + "%";
    trimLeftVal.textContent = trimLeft.value + "%";
    trimRightVal.textContent = trimRight.value + "%";
    invoke("update_look_settings", {
      look: {
        mode: lookMode.value,
        darkCutoff: Number(lookCutoff.value),
        backingPercent: Number(lookBacking.value),
        opacityPercent: Number(lookOpacity.value),
        autoFlip: lookAutoflip.checked,
        trimTop: Number(trimTop.value),
        trimBottom: Number(trimBottom.value),
        trimLeft: Number(trimLeft.value),
        trimRight: Number(trimRight.value),
      },
    }).catch(function () {});
  }

  [lookMode, lookAutoflip].forEach(function (el) {
    el.addEventListener("change", saveLook);
  });
  [lookCutoff, lookBacking, lookOpacity, trimTop, trimBottom, trimLeft, trimRight].forEach(
    function (el) {
      el.addEventListener("input", saveLook);
    }
  );
  trimResetBtn.addEventListener("click", function () {
    trimTop.value = "0";
    trimBottom.value = "0";
    trimLeft.value = "0";
    trimRight.value = "0";
    saveLook();
  });

  qualityApplyBtn.addEventListener("click", function () {
    invoke("update_quality_settings", {
      quality: {
        mode: qualityMode.value,
        customShortSide: Number(customShort.value),
        customFps: Number(customFps.value),
        customBitrateMbps: Number(customBitrate.value),
      },
    }).catch(function () {});
  });

  pairBtn.addEventListener("click", async function () {
    wifiStatus.className = "status";
    wifiStatus.textContent = "Pairing…";
    var codeVal = pairCode.value;
    pairCode.value = ""; // clear code from input immediately
    try {
      var msg = await invoke("wifi_pair", { addr: pairAddr.value, code: codeVal });
      wifiStatus.textContent = msg;
    } catch (e) {
      wifiStatus.className = "status error";
      wifiStatus.textContent = String(e);
    }
  });

  wifiConnectBtn.addEventListener("click", async function () {
    wifiStatus.className = "status";
    wifiStatus.textContent = "Connecting…";
    try {
      var msg = await invoke("wifi_connect", { addr: wifiAddr.value });
      wifiStatus.textContent = msg;
    } catch (e) {
      wifiStatus.className = "status error";
      wifiStatus.textContent = String(e);
    }
  });

  smallerBtn.addEventListener("click", function () {
    invoke("step_card_size", { deltaPx: -48 }).catch(function () {});
  });

  biggerBtn.addEventListener("click", function () {
    invoke("step_card_size", { deltaPx: 48 }).catch(function () {});
  });

  closeBtn.addEventListener("click", function () {
    invoke("hide_settings").catch(function () {});
  });

  listen("status", function (ev) {
    renderStatus(ev.payload);
  });

  listen("quality_settings_changed", function (ev) {
    if (!ev.payload) return;
    qualityMode.value = ev.payload.mode;
    customQuality.hidden = ev.payload.mode !== "custom";
  });

  listen("look_settings_changed", function (ev) {
    if (!ev.payload) return;
    lookMode.value = ev.payload.mode;
  });

  invoke("get_status").then(renderStatus).catch(function () {});
  invoke("get_settings")
    .then(function (s) {
      if (!s) return;
      if (s.look) {
        lookMode.value = s.look.mode;
        lookCutoff.value = String(s.look.darkCutoff);
        lookCutoffVal.textContent = s.look.darkCutoff + "%";
        lookBacking.value = String(s.look.backingPercent);
        lookBackingVal.textContent = s.look.backingPercent + "%";
        lookOpacity.value = String(s.look.opacityPercent);
        lookOpacityVal.textContent = s.look.opacityPercent + "%";
        lookAutoflip.checked = Boolean(s.look.autoFlip);
        trimTop.value = String(s.look.trimTop);
        trimTopVal.textContent = s.look.trimTop + "%";
        trimBottom.value = String(s.look.trimBottom);
        trimBottomVal.textContent = s.look.trimBottom + "%";
        trimLeft.value = String(s.look.trimLeft);
        trimLeftVal.textContent = s.look.trimLeft + "%";
        trimRight.value = String(s.look.trimRight);
        trimRightVal.textContent = s.look.trimRight + "%";
      }
      if (s.scrcpyFolder) folderPath.value = s.scrcpyFolder;
      if (s.lastWifiAddr) wifiAddr.value = s.lastWifiAddr;
      if (s.quality) {
        qualityMode.value = s.quality.mode;
        customQuality.hidden = s.quality.mode !== "custom";
        customShort.value = String(s.quality.customShortSide);
        customFps.value = String(s.quality.customFps);
        customBitrate.value = String(s.quality.customBitrateMbps);
      }
      if (s.scroll) {
        scrollSpeed.value = String(s.scroll.speedPercent);
        scrollSpeedVal.textContent = s.scroll.speedPercent + "%";
        scrollStep.value = s.scroll.buttonStep;
        scrollSide.value = s.scroll.side;
        scrollReverse.checked = Boolean(s.scroll.reverse);
      }
      if (s.ui) {
        uiFreeze.checked = s.ui.showFreezeBtn !== false;
        uiStart.checked = s.ui.showStartBtn !== false;
        uiHide.checked = s.ui.showHideBtn !== false;
        uiSide.checked = s.ui.showSideBar !== false;
        uiBottom.checked = s.ui.showBottomBar !== false;
        uiHud.checked = s.ui.showHud !== false;
      }
    })
    .catch(function () {});
})();
