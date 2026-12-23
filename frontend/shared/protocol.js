// Pure binary envelope parser and frame replacement helper (DOM-free for `node --test`).
(function (root) {
  "use strict";

  function parseEnvelope(buf) {
    if (!buf || buf.byteLength < 1) return null;
    var view = new DataView(buf);
    var type = view.getUint8(0);
    if (type === 1 && view.byteLength >= 9) {
      return {
        type: "session",
        width: view.getUint32(1, true),
        height: view.getUint32(5, true),
      };
    }
    if (type === 2 && view.byteLength >= 18) {
      var flags = view.getUint8(1);
      var ptsLo = view.getUint32(2, true);
      var ptsHi = view.getUint32(6, true);
      return {
        type: "frame",
        isConfig: (flags & 1) !== 0,
        isKey: (flags & 2) !== 0,
        ptsUs: ptsHi * 4294967296 + ptsLo,
        rustRecvMs: view.getFloat64(10, true),
        payload: new Uint8Array(buf, 18),
      };
    }
    return null;
  }

  function concatBytes(a, b) {
    var out = new Uint8Array(a.length + b.length);
    out.set(a, 0);
    out.set(b, a.length);
    return out;
  }

  function dotClassForState(state) {
    if (state === "live") return "green";
    if (state === "connecting" || state === "reconnecting") return "amber";
    return "red";
  }

  var api = {
    parseEnvelope: parseEnvelope,
    concatBytes: concatBytes,
    dotClassForState: dotClassForState,
  };

  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else {
    root.SallyProtocol = api;
  }
})(typeof window !== "undefined" ? window : globalThis);
