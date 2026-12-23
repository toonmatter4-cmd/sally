(function () {
  "use strict";

  var tauri = window.__TAURI__;
  var invoke = tauri.core.invoke;
  var listen = tauri.event.listen;
  var Channel = tauri.core.Channel;
  var P = window.SallyProtocol;

  var pill = document.getElementById("pill");
  var stageEl = document.getElementById("stage");
  var dot = document.getElementById("dot");
  var statusText = document.getElementById("status-text");
  var freezeBtn = document.getElementById("freeze-btn");
  var toggleBtn = document.getElementById("toggle-btn");
  var settingsBtn = document.getElementById("settings-btn");
  var hideBtn = document.getElementById("hide-btn");
  var closeBtn = document.getElementById("close-btn");
  var resizeGrip = document.getElementById("resize-grip");
  var deviceBar = document.getElementById("device-bar");
  var deviceSelect = document.getElementById("device-select");
  var canvas = document.getElementById("video-canvas");
  var protectWarn = document.getElementById("protect-warn");
  var scrollWarn = document.getElementById("scroll-warn");
  var clickBadge = document.getElementById("click-badge");
  var scrollStrip = document.getElementById("scroll-strip");
  var scrollUpBtn = document.getElementById("scroll-up");
  var scrollDownBtn = document.getElementById("scroll-down");
  var scrollTrack = document.getElementById("scroll-track");
  var hscrollStrip = document.getElementById("hscroll-strip");
  var scrollLeftBtn = document.getElementById("scroll-left");
  var scrollRightBtn = document.getElementById("scroll-right");
  var hscrollTrack = document.getElementById("hscroll-track");
  var hud = document.getElementById("hud");
  var scrollWarnTimer = null;

  // WebGL2 renderer
  var gl = canvas.getContext("webgl2", {
    alpha: true,
    antialias: false,
    desynchronized: true,
    powerPreference: "high-performance",
  });
  var glTex = null;
  var uSeeThrough = null;
  var uCutoff = null;
  var uBacking = null;
  var uInvert = null;
  var uCrop = null;

  function initGL() {
    if (!gl) return false;
    var vsSrc =
      "attribute vec2 a_pos; varying vec2 v_uv;" +
      "void main(){ v_uv = vec2(a_pos.x*0.5+0.5, 0.5-a_pos.y*0.5); gl_Position = vec4(a_pos,0.0,1.0); }";
    var fsSrc =
      "precision mediump float;" +
      "varying vec2 v_uv;" +
      "uniform sampler2D u_tex;" +
      "uniform float u_see_through;" +
      "uniform float u_cutoff;" +
      "uniform float u_backing;" +
      "uniform float u_invert;" +
      "uniform vec4 u_crop;" + // (left, top, right, bottom)
      "void main(){" +
      "  vec2 uv = vec2(mix(u_crop.x, 1.0 - u_crop.z, v_uv.x), mix(u_crop.y, 1.0 - u_crop.w, v_uv.y));" +
      "  vec3 col = texture2D(u_tex, uv).rgb;" +
      "  if (u_invert > 0.5) { col = 1.0 - col; }" +
      "  if (u_see_through > 0.5) {" +
      "    float luma = dot(col, vec3(0.299, 0.587, 0.114));" +
      "    float a = smoothstep(u_cutoff * 0.65, u_cutoff + 0.08, luma);" +
      "    float out_a = clamp(a + (1.0 - a) * u_backing, 0.0, 1.0);" +
      "    vec3 out_rgb = mix(vec3(0.05, 0.06, 0.08), col, a);" +
      "    gl_FragColor = vec4(out_rgb * out_a, out_a);" +
      "  } else {" +
      "    gl_FragColor = vec4(col, 1.0);" +
      "  }" +
      "}";
    function compile(type, src) {
      var s = gl.createShader(type);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      return s;
    }
    var prog = gl.createProgram();
    gl.attachShader(prog, compile(gl.VERTEX_SHADER, vsSrc));
    gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, fsSrc));
    gl.linkProgram(prog);
    gl.useProgram(prog);

    uSeeThrough = gl.getUniformLocation(prog, "u_see_through");
    uCutoff = gl.getUniformLocation(prog, "u_cutoff");
    uBacking = gl.getUniformLocation(prog, "u_backing");
    uInvert = gl.getUniformLocation(prog, "u_invert");
    uCrop = gl.getUniformLocation(prog, "u_crop");

    var buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
      gl.STATIC_DRAW
    );
    var loc = gl.getAttribLocation(prog, "a_pos");
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

    glTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, glTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    return true;
  }
  initGL();

  // State
  var running = false;
  var frozen = false;
  var phoneControl = false;
  var touchActive = false;
  var lastTouchMoveMs = 0;
  var restartingForBacklog = false;
  var decoder = null;
  var chosenCodec = "avc1.42E01F";
  var spsPps = null;
  var needsKeyFrame = true;
  var pendingFrame = null;
  var rafScheduled = false;
  var decodeSubmitMs = new Map();
  var sessionW = 0;
  var sessionH = 0;
  var lastDiag = { affinity: 0, protected: false };
  var lastStatus = { state: "disconnected", message: "adb folder not set", adbPath: "", adbVersion: "" };

  // Metrics: `replacedDecoded` counts ONLY decoded VideoFrames replaced before drawing.
  var arrAvg = 0;
  var decAvg = 0;
  var drawAvg = 0;
  var replacedDecoded = 0;
  var backlogResets = 0;
  var fps = 0;
  var fpsFrames = 0;
  var fpsStart = performance.now();

  function ema(prev, val) {
    return prev === 0 ? val : prev * 0.85 + val * 0.15;
  }

  function clearCanvas() {
    if (gl) {
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
  }

  function updateHud() {
    var q = decoder ? decoder.decodeQueueSize : 0;
    var protectLabel = lastDiag.protected
      ? "HIDDEN(17)"
      : "NOT HIDDEN(" + lastDiag.affinity + ")";
    var adbLine = lastStatus.adbPath
      ? lastStatus.adbVersion + " @ " + lastStatus.adbPath
      : "adb folder not set";
    hud.textContent = [
      "protect: " + protectLabel + "  codec: " + chosenCodec,
      "size: " + sessionW + "x" + sessionH + "  fps: " + fps + "  q: " + q + "  replaced: " + replacedDecoded + "  resets: " + backlogResets,
      "ipc: " + arrAvg.toFixed(1) + "ms  dec: " + decAvg.toFixed(1) + "ms  draw: " + drawAvg.toFixed(1) + "ms",
      adbLine,
    ].join("\n");
  }

  function scheduleDraw(frame) {
    if (pendingFrame) {
      pendingFrame.close();
      replacedDecoded += 1;
    }
    pendingFrame = frame;
    if (!rafScheduled) {
      rafScheduled = true;
      requestAnimationFrame(drawNewest);
    }
  }

  var lookSettings = {
    mode: "seethrough",
    darkCutoff: 18,
    backingPercent: 35,
    opacityPercent: 100,
    autoFlip: true,
    trimTop: 0,
    trimBottom: 0,
    trimLeft: 0,
    trimRight: 0,
  };
  var autoInverted = false;
  var flipCandidateSince = 0;
  var lastLumaSampleMs = 0;
  var probeCanvas = document.createElement("canvas");
  probeCanvas.width = 16;
  probeCanvas.height = 16;
  var probeCtx = probeCanvas.getContext("2d", { willReadFrequently: true });

  function applyLookCss() {
    canvas.style.opacity = String((lookSettings.opacityPercent || 100) / 100);
    var stage = document.getElementById("stage");
    stage.style.background =
      lookSettings.mode === "solid" ? "rgba(10, 14, 20, 0.85)" : "transparent";
  }

  function updateAutoFlip(frame) {
    if (!lookSettings.autoFlip || !probeCtx) {
      autoInverted = false;
      flipCandidateSince = 0;
      return;
    }
    var now = performance.now();
    if (now - lastLumaSampleMs < 400) return;
    lastLumaSampleMs = now;
    try {
      probeCtx.drawImage(frame, 0, 0, 16, 16);
      var data = probeCtx.getImageData(0, 0, 16, 16).data;
      var sum = 0;
      for (var i = 0; i < data.length; i += 4) {
        sum += data[i] * 0.299 + data[i + 1] * 0.587 + data[i + 2] * 0.114;
      }
      var avg = sum / (256 * 255);
      // Hysteresis: flip ON above 0.72, OFF below 0.55, held for >= 600 ms.
      var wantFlip = autoInverted ? avg > 0.55 : avg > 0.72;
      if (wantFlip !== autoInverted) {
        if (flipCandidateSince === 0) {
          flipCandidateSince = now;
        } else if (now - flipCandidateSince >= 600) {
          autoInverted = wantFlip;
          flipCandidateSince = 0;
        }
      } else {
        flipCandidateSince = 0;
      }
    } catch (e) {}
  }

  function drawNewest() {
    rafScheduled = false;
    var frame = pendingFrame;
    pendingFrame = null;
    if (!frame) return;

    if (frozen) {
      // Keep the displayed frame untouched; close incoming frames immediately.
      frame.close();
      return;
    }

    var t0 = performance.now();
    updateAutoFlip(frame);
    if (gl) {
      var stage = document.getElementById("stage");
      var cw = stage.clientWidth;
      var ch = stage.clientHeight;
      var cropL = (lookSettings.trimLeft || 0) / 100;
      var cropR = (lookSettings.trimRight || 0) / 100;
      var cropT = (lookSettings.trimTop || 0) / 100;
      var cropB = (lookSettings.trimBottom || 0) / 100;
      var fw = frame.displayWidth * Math.max(0.1, 1 - cropL - cropR);
      var fh = frame.displayHeight * Math.max(0.1, 1 - cropT - cropB);
      if (cw > 0 && ch > 0 && fw > 0 && fh > 0) {
        var scale = Math.min(cw / fw, ch / fh);
        var dw = Math.max(1, Math.round(fw * scale));
        var dh = Math.max(1, Math.round(fh * scale));
        if (canvas.width !== dw || canvas.height !== dh) {
          canvas.width = dw;
          canvas.height = dh;
        }
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT);
        gl.uniform1f(uSeeThrough, lookSettings.mode === "solid" ? 0.0 : 1.0);
        gl.uniform1f(uCutoff, (lookSettings.darkCutoff || 18) / 100);
        gl.uniform1f(uBacking, (lookSettings.backingPercent || 0) / 100);
        gl.uniform1f(uInvert, autoInverted ? 1.0 : 0.0);
        gl.uniform4f(uCrop, cropL, cropT, cropR, cropB);
        gl.bindTexture(gl.TEXTURE_2D, glTex);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, frame);
        gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      }
    }
    frame.close();
    drawAvg = ema(drawAvg, performance.now() - t0);
    fpsFrames += 1;
    var now = performance.now();
    if (now - fpsStart >= 1000) {
      fps = Math.round((fpsFrames * 1000) / (now - fpsStart));
      fpsFrames = 0;
      fpsStart = now;
    }
  }

  async function pickCodec() {
    if (typeof VideoDecoder === "undefined") return null;
    var candidates = [
      "avc1.42E01F",
      "avc1.420028",
      "avc1.4D4028",
      "avc1.640028",
      "avc1.640033",
    ];
    for (var i = 0; i < candidates.length; i++) {
      try {
        var res = await VideoDecoder.isConfigSupported({
          codec: candidates[i],
          optimizeForLatency: true,
        });
        if (res.supported) return candidates[i];
      } catch (e) {}
    }
    return null;
  }

  function closeDecoder() {
    if (pendingFrame) {
      pendingFrame.close();
      pendingFrame = null;
    }
    decodeSubmitMs.clear();
    if (decoder) {
      try {
        if (decoder.state !== "closed") decoder.close();
      } catch (e) {}
      decoder = null;
    }
    needsKeyFrame = true;
  }

  function ensureDecoder() {
    if (decoder && decoder.state === "configured") return;
    closeDecoder();
    decoder = new VideoDecoder({
      output: function (frame) {
        var submit = decodeSubmitMs.get(frame.timestamp);
        if (submit !== undefined) {
          decodeSubmitMs.delete(frame.timestamp);
          decAvg = ema(decAvg, performance.now() - submit);
        }
        scheduleDraw(frame);
      },
      error: function () {
        needsKeyFrame = true;
      },
    });
    decoder.configure({
      codec: chosenCodec,
      optimizeForLatency: true,
    });
  }

  function handlePacket(raw) {
    if (!running || !raw) return;
    var buf = raw instanceof ArrayBuffer ? raw : raw.buffer ? raw.buffer : null;
    var msg = P.parseEnvelope(buf);
    if (!msg) return;

    if (msg.type === "session") {
      sessionW = msg.width;
      sessionH = msg.height;
      needsKeyFrame = true;
      return;
    }

    var arrivalMs = Math.max(0, Date.now() - msg.rustRecvMs);
    arrAvg = ema(arrAvg, arrivalMs);

    if (msg.isConfig) {
      spsPps = new Uint8Array(msg.payload);
      needsKeyFrame = true;
      return;
    }

    if (needsKeyFrame) {
      if (!msg.isKey) return;
      ensureDecoder();
      needsKeyFrame = false;
    }

    if (!decoder || decoder.state !== "configured") return;

    if (decoder.decodeQueueSize > 8 && !restartingForBacklog) {
      restartingForBacklog = true;
      backlogResets += 1;
      closeDecoder();
      start().finally(function () {
        restartingForBacklog = false;
      });
      return;
    }

    var data = msg.isKey && spsPps ? P.concatBytes(spsPps, msg.payload) : msg.payload;
    decodeSubmitMs.set(msg.ptsUs, performance.now());
    try {
      decoder.decode(
        new EncodedVideoChunk({
          type: msg.isKey ? "key" : "delta",
          timestamp: msg.ptsUs,
          data: data,
        })
      );
    } catch (e) {
      needsKeyFrame = true;
    }
  }

  async function start() {
    var codec = await pickCodec();
    if (!codec) {
      await invoke("report_decoder_unsupported").catch(function () {});
      return;
    }
    chosenCodec = codec;
    running = true;
    spsPps = null;
    needsKeyFrame = true;
    toggleBtn.textContent = "Stop";

    var ch = new Channel();
    ch.onmessage = handlePacket;
    try {
      await invoke("start_stream", { channel: ch });
    } catch (e) {
      running = false;
      toggleBtn.textContent = "Start";
      dot.className = "dot red";
      statusText.textContent = String(e);
    }
  }

  async function stop() {
    running = false;
    toggleBtn.textContent = "Start";
    closeDecoder();
    canvas.classList.remove("dimmed");
    await invoke("stop_stream").catch(function () {});
  }

  function applyFreezeUi() {
    freezeBtn.classList.toggle("active", frozen);
    scrollStrip.classList.toggle("disabled", frozen);
    hscrollStrip.classList.toggle("disabled", frozen);
    if (frozen) {
      dot.className = "dot amber";
      statusText.textContent = "FROZEN";
    } else {
      applyStatus(lastStatus);
    }
  }

  function showScrollWarn(msg) {
    scrollWarn.textContent = msg || "Scroll blocked by the phone";
    scrollWarn.hidden = false;
    if (scrollWarnTimer) clearTimeout(scrollWarnTimer);
    scrollWarnTimer = setTimeout(function () {
      scrollWarn.hidden = true;
    }, 2500);
  }

  function applyScrollSide(side) {
    scrollStrip.classList.toggle("left", side === "left");
    scrollStrip.classList.toggle("right", side !== "left");
  }

  function applyUiVisibility(ui) {
    if (!ui) return;
    freezeBtn.hidden = ui.showFreezeBtn === false;
    toggleBtn.hidden = ui.showStartBtn === false;
    hideBtn.hidden = ui.showHideBtn === false;
    scrollStrip.hidden = ui.showSideBar === false;
    hscrollStrip.hidden = ui.showBottomBar === false;
    hud.hidden = ui.showHud === false;
    hud.style.bottom = hscrollStrip.hidden ? "8px" : "34px";
    reportRects();
  }

  // Side scroll strip: buttons, wheel, and drag.
  scrollUpBtn.addEventListener("click", function () {
    if (frozen) return;
    invoke("scroll_button", { direction: 1.0 }).catch(showScrollWarn);
  });

  scrollDownBtn.addEventListener("click", function () {
    if (frozen) return;
    invoke("scroll_button", { direction: -1.0 }).catch(showScrollWarn);
  });

  scrollStrip.addEventListener(
    "wheel",
    function (ev) {
      ev.preventDefault();
      if (frozen) return;
      var delta = ev.deltaY < 0 ? 1.0 : -1.0;
      invoke("scroll_analog", { delta: delta }).catch(showScrollWarn);
    },
    { passive: false }
  );

  var trackDragging = false;
  var trackLastY = 0;
  var trackLastSend = 0;

  scrollTrack.addEventListener("mousedown", function (ev) {
    ev.preventDefault();
    if (frozen) return;
    trackDragging = true;
    trackLastY = ev.screenY;
  });

  window.addEventListener("mousemove", function (ev) {
    if (!trackDragging) return;
    var now = performance.now();
    if (now - trackLastSend < 30) return;
    var dy = ev.screenY - trackLastY;
    if (Math.abs(dy) < 2) return;
    trackLastY = ev.screenY;
    trackLastSend = now;
    // Dragging down moves finger up (scrolls page down); dragging up scrolls page up.
    var norm = Math.max(-4, Math.min(4, -dy / 18));
    invoke("scroll_analog", { delta: norm }).catch(showScrollWarn);
  });

  // Bottom horizontal scroll strip: buttons, wheel, and drag.
  scrollLeftBtn.addEventListener("click", function () {
    if (frozen) return;
    invoke("scroll_button", { direction: 1.0, axis: "x" }).catch(showScrollWarn);
  });

  scrollRightBtn.addEventListener("click", function () {
    if (frozen) return;
    invoke("scroll_button", { direction: -1.0, axis: "x" }).catch(showScrollWarn);
  });

  hscrollStrip.addEventListener(
    "wheel",
    function (ev) {
      ev.preventDefault();
      if (frozen) return;
      var d = ev.deltaX !== 0 ? ev.deltaX : ev.deltaY;
      var delta = d < 0 ? 1.0 : -1.0;
      invoke("scroll_analog", { delta: delta, axis: "x" }).catch(showScrollWarn);
    },
    { passive: false }
  );

  var htrackDragging = false;
  var htrackLastX = 0;
  var htrackLastSend = 0;

  hscrollTrack.addEventListener("mousedown", function (ev) {
    ev.preventDefault();
    if (frozen) return;
    htrackDragging = true;
    htrackLastX = ev.screenX;
  });

  window.addEventListener("mousemove", function (ev) {
    if (!htrackDragging) return;
    var now = performance.now();
    if (now - htrackLastSend < 30) return;
    var dx = ev.screenX - htrackLastX;
    if (Math.abs(dx) < 2) return;
    htrackLastX = ev.screenX;
    htrackLastSend = now;
    var norm = Math.max(-4, Math.min(4, -dx / 18));
    invoke("scroll_analog", { delta: norm, axis: "x" }).catch(showScrollWarn);
  });

  window.addEventListener("mouseup", function () {
    trackDragging = false;
    htrackDragging = false;
  });

  function applyStatus(s) {
    if (!s) return;
    lastStatus = s;
    if (frozen) {
      dot.className = "dot amber";
      statusText.textContent = "FROZEN";
      return;
    }
    dot.className = "dot " + P.dotClassForState(s.state);

    if (s.state === "live") {
      statusText.textContent = s.deviceName || "Live";
      canvas.classList.remove("dimmed");
    } else if (s.state === "reconnecting") {
      statusText.textContent = s.message || "Reconnecting…";
      canvas.classList.add("dimmed");
    } else if (s.state === "connecting") {
      statusText.textContent = s.message || "Connecting…";
    } else {
      statusText.textContent = s.message || "Disconnected";
      canvas.classList.add("dimmed");
    }

    if (Array.isArray(s.devices) && s.devices.length > 1) {
      deviceBar.hidden = false;
      deviceSelect.innerHTML = "";
      s.devices.forEach(function (d) {
        var opt = document.createElement("option");
        opt.value = d.serial;
        opt.textContent = d.label;
        deviceSelect.appendChild(opt);
      });
    } else {
      deviceBar.hidden = true;
    }
    reportRects();
  }

  // Controls
  freezeBtn.addEventListener("click", function () {
    invoke("toggle_freeze").catch(function () {});
  });

  settingsBtn.addEventListener("click", function () {
    invoke("toggle_settings").catch(function () {});
  });

  hideBtn.addEventListener("click", function () {
    invoke("hide_overlay").catch(function () {});
  });

  deviceSelect.addEventListener("change", function () {
    if (deviceSelect.value) {
      invoke("select_device", { serial: deviceSelect.value }).catch(function () {});
    }
  });

  toggleBtn.addEventListener("click", function () {
    if (running) stop();
    else start();
  });

  closeBtn.addEventListener("click", function () {
    running = false;
    closeDecoder();
    invoke("close_app").catch(function () {});
  });

  // Corner resize grip keeping phone aspect ratio.
  var resizing = false;
  var resizeStartY = 0;
  var resizeStartH = 0;
  var lastResizeCall = 0;

  resizeGrip.addEventListener("mousedown", function (ev) {
    ev.preventDefault();
    resizing = true;
    resizeStartY = ev.screenY;
    resizeStartH = window.innerHeight;
  });

  window.addEventListener("mousemove", function (ev) {
    if (!resizing) return;
    var now = performance.now();
    if (now - lastResizeCall < 35) return;
    lastResizeCall = now;
    var nextH = Math.max(260, Math.round(resizeStartH + (ev.screenY - resizeStartY)));
    var aspect = sessionW > 0 && sessionH > 0 ? sessionW / sessionH : 1260 / 2800;
    invoke("resize_card", { heightPx: nextH, aspect: aspect }).catch(function () {});
  });

  window.addEventListener("mouseup", function () {
    resizing = false;
  });

  function syncLayout() {
    var pillRect = pill.getBoundingClientRect();
    var top = Math.max(48, Math.round(pillRect.bottom + 6));
    if (!deviceBar.hidden) {
      deviceBar.style.top = top + "px";
      top += Math.round(deviceBar.getBoundingClientRect().height + 6);
    }
    stageEl.style.top = top + "px";
    scrollStrip.style.top = top + 6 + "px";
  }

  function reportRects() {
    syncLayout();
    var dpr = window.devicePixelRatio || 1;
    var els = document.querySelectorAll(".interactive");
    var rects = [];
    for (var i = 0; i < els.length; i++) {
      if (els[i].hidden) continue;
      var r = els[i].getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        rects.push({
          x: r.left * dpr,
          y: r.top * dpr,
          w: r.width * dpr,
          h: r.height * dpr,
        });
      }
    }
    invoke("set_interactive_rects", { rects: rects }).catch(function () {});
  }

  // Events from Rust
  listen("status", function (ev) {
    applyStatus(ev.payload);
  });

  listen("diag", function (ev) {
    if (!ev.payload) return;
    lastDiag = ev.payload;
    protectWarn.hidden = Boolean(lastDiag.protected && lastDiag.affinity === 17);
  });

  listen("freeze_changed", function (ev) {
    frozen = Boolean(ev.payload);
    applyFreezeUi();
  });

  listen("scroll_settings_changed", function (ev) {
    if (ev.payload && ev.payload.side) applyScrollSide(ev.payload.side);
  });

  listen("ui_settings_changed", function (ev) {
    applyUiVisibility(ev.payload);
  });

  listen("look_settings_changed", function (ev) {
    if (!ev.payload) return;
    lookSettings = ev.payload;
    applyLookCss();
  });

  listen("scroll_error", function (ev) {
    showScrollWarn(String(ev.payload || "Scroll blocked by the phone"));
  });

  // Phone Control mode (Ctrl+Alt+D): tap, drag/swipe, and wheel directly on the phone canvas.
  function canvasNormCoords(ev) {
    var r = canvas.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return null;
    var nx = Math.max(0, Math.min(1, (ev.clientX - r.left) / r.width));
    var ny = Math.max(0, Math.min(1, (ev.clientY - r.top) / r.height));
    return { x: nx, y: ny };
  }

  canvas.addEventListener("pointerdown", function (ev) {
    if (!phoneControl || frozen || ev.button !== 0) return;
    var pt = canvasNormCoords(ev);
    if (!pt) return;
    ev.preventDefault();
    touchActive = true;
    try { canvas.setPointerCapture(ev.pointerId); } catch (e) {}
    invoke("touch_event", { action: 0, normX: pt.x, normY: pt.y }).catch(showScrollWarn);
  });

  canvas.addEventListener("pointermove", function (ev) {
    if (!touchActive || !phoneControl || frozen) return;
    var now = performance.now();
    if (now - lastTouchMoveMs < 12) return;
    lastTouchMoveMs = now;
    var pt = canvasNormCoords(ev);
    if (!pt) return;
    invoke("touch_event", { action: 2, normX: pt.x, normY: pt.y }).catch(function () {});
  });

  function endTouch(ev) {
    if (!touchActive) return;
    touchActive = false;
    var pt = canvasNormCoords(ev) || { x: 0.5, y: 0.5 };
    invoke("touch_event", { action: 1, normX: pt.x, normY: pt.y }).catch(function () {});
  }

  canvas.addEventListener("pointerup", endTouch);
  canvas.addEventListener("pointercancel", endTouch);

  canvas.addEventListener(
    "wheel",
    function (ev) {
      if (!phoneControl || frozen) return;
      ev.preventDefault();
      if (Math.abs(ev.deltaY) >= Math.abs(ev.deltaX)) {
        var vy = ev.deltaY < 0 ? 1.0 : -1.0;
        invoke("scroll_analog", { delta: vy }).catch(showScrollWarn);
      } else {
        var vx = ev.deltaX < 0 ? 1.0 : -1.0;
        invoke("scroll_analog", { delta: vx, axis: "x" }).catch(showScrollWarn);
      }
    },
    { passive: false }
  );

  function applyInteractionMode(disabled, pc) {
    phoneControl = Boolean(pc);
    if (!disabled && !phoneControl) {
      clickBadge.hidden = true;
      clickBadge.classList.remove("control");
      return;
    }
    clickBadge.hidden = false;
    if (phoneControl) {
      clickBadge.classList.add("control");
      clickBadge.textContent = "Phone Control ON (Ctrl+Alt+D)";
    } else {
      clickBadge.classList.remove("control");
      clickBadge.textContent = "Click-through OFF (Ctrl+Shift+D)";
    }
  }

  listen("interaction_mode_changed", function (ev) {
    var p = ev.payload || {};
    applyInteractionMode(p.clickThroughDisabled, p.phoneControl);
  });

  // Panic (spec section 7a): clear canvas, stop accepting frames, close decoder, drop queued video.
  listen("panic_clear", function () {
    running = false;
    frozen = false;
    spsPps = null;
    toggleBtn.textContent = "Start";
    freezeBtn.classList.remove("active");
    closeDecoder();
    clearCanvas();
  });

  listen("reconnect_after_panic", function () {
    if (lastStatus.adbPath) {
      start();
    }
  });

  window.addEventListener("resize", reportRects);
  reportRects();
  setInterval(reportRects, 1000);
  setInterval(updateHud, 250);
  invoke("get_status").then(applyStatus).catch(function () {});
  invoke("get_settings")
    .then(function (s) {
      if (!s) return;
      if (s.scroll && s.scroll.side) applyScrollSide(s.scroll.side);
      if (s.ui) applyUiVisibility(s.ui);
      if (s.look) {
        lookSettings = s.look;
        applyLookCss();
      }
    })
    .catch(function () {});
  invoke("get_diag").then(function (d) {
    if (d) {
      lastDiag = d;
      protectWarn.hidden = Boolean(lastDiag.protected && lastDiag.affinity === 17);
      clickBadge.hidden = true;
      applyInteractionMode(lastDiag.clickThroughDisabled, lastDiag.phoneControl);
    }
  }).catch(function () {});
})();
