(function () {
  "use strict";

  var tauri = window.__TAURI__;
  var invoke = tauri.core.invoke;
  var listen = tauri.event.listen;

  var folderBtn = document.getElementById("folder-btn");
  var folderStatus = document.getElementById("folder-status");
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
  var closeBtn = document.getElementById("close-btn");

  function saveUi() {
    invoke("update_ui_settings", {
      ui: {
        showFreezeBtn: uiFreeze.checked,
        showStartBtn: uiStart.checked,
        showHideBtn: uiHide.checked,
        showSideBar: uiSide.checked,
        showBottomBar: uiBottom.checked,
      },
    }).catch(function () {});
  }

  [uiFreeze, uiStart, uiHide, uiSide, uiBottom].forEach(function (el) {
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

  folderBtn.addEventListener("click", async function () {
    try {
      var info = await invoke("choose_scrcpy_folder");
      if (info) {
        folderStatus.className = "status";
        folderStatus.textContent = info.adbVersion + " @ " + info.adbPath;
      }
    } catch (e) {
      folderStatus.className = "status error";
      folderStatus.textContent = String(e);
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

  invoke("get_status").then(renderStatus).catch(function () {});
  invoke("get_settings")
    .then(function (s) {
      if (!s) return;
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
      }
    })
    .catch(function () {});
})();
