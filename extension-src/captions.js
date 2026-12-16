// Safe Guard caption translation on YouTube.
//
// While the player shows captions, each new caption line is translated by
// Apple's Translation on this Mac (through the native handler) and shown
// just above YouTube's own captions. Off by default; the popup's YouTube
// section turns it on (storage key safeguardCaptionsV1 { enabled }).

(() => {
  "use strict";

  const api = typeof browser !== "undefined" ? browser : chrome;
  if (window.top !== window || window.__safeguardCaptions) return;
  window.__safeguardCaptions = true;

  const KEY = "safeguardCaptionsV1";
  let enabled = false;
  let observer = null;
  let overlay = null;
  let lastText = "";
  let pending = 0;
  let failed = "";
  const cache = new Map();
  const recent = [];

  const captionText = () => {
    const lines = Array.from(document.querySelectorAll(".ytp-caption-window-container .caption-visual-line"))
      .map((line) => line.textContent.replace(/\s+/g, " ").trim())
      .filter(Boolean);
    if (lines.length) return lines.join(" ");
    return Array.from(document.querySelectorAll(".ytp-caption-segment")).map((s) => s.textContent.trim()).filter(Boolean).join(" ");
  };

  const ensureOverlay = (player) => {
    if (overlay && overlay.parentNode === player) return overlay;
    overlay?.remove();
    overlay = document.createElement("div");
    overlay.setAttribute("data-safeguard-captions", "");
    Object.assign(overlay.style, {
      position: "absolute", left: "50%", transform: "translateX(-50%)", zIndex: "60", maxWidth: "80%",
      padding: "3px 10px", borderRadius: "6px", background: "rgba(8, 8, 8, 0.75)", color: "#ffe066",
      font: "600 clamp(14px, 2.1vw, 26px)/1.35 -apple-system, system-ui, sans-serif", textAlign: "center",
      pointerEvents: "none", whiteSpace: "pre-wrap", display: "none",
    });
    player.appendChild(overlay);
    return overlay;
  };

  const show = (text) => {
    const player = document.querySelector("#movie_player");
    if (!player) return;
    const node = ensureOverlay(player);
    if (!text) {
      node.style.display = "none";
      return;
    }
    node.textContent = text;
    node.style.display = "block";
    const captions = document.querySelector(".ytp-caption-window-container .caption-window");
    const playerRect = player.getBoundingClientRect();
    const rect = captions?.getBoundingClientRect();
    if (rect && rect.height) {
      node.style.top = "";
      node.style.bottom = `${Math.max(8, playerRect.bottom - rect.top + 6)}px`;
    } else {
      node.style.bottom = "14%";
    }
  };

  const languageName = (code) => {
    try { return new Intl.DisplayNames([navigator.language], { type: "language" }).of(code) || code; } catch { return code; }
  };
  const describeFailure = (response) => {
    if (!response) return "";
    const pair = `${languageName(response.source || "")} → ${languageName(response.target || "")}`;
    const message = (key, fallback) => {
      try { return api.i18n.getMessage(key, [pair]) || fallback; } catch { return fallback; }
    };
    if (response.needsDownload) return message("captions_download", `Download ${pair} in System Settings › General › Language & Region › Translation Languages.`);
    if (response.source && response.target && response.error) return message("captions_unavailable", `Translation ${pair} is not available.`);
    return "";
  };

  const translate = async (text) => {
    if (cache.has(text)) return cache.get(text);
    const response = await api.runtime.sendMessage({
      action: "safeguard:translateCaptions",
      texts: [text],
      context: recent.join(" "),
      target: navigator.language || "",
    }).catch(() => null);
    if (!response || response.ok !== true) {
      failed = describeFailure(response);
      return null;
    }
    failed = "";
    const result = response.same ? "" : (response.texts?.[0] || "");
    cache.set(text, result);
    if (cache.size > 500) cache.delete(cache.keys().next().value);
    return result;
  };

  const onChange = () => {
    const text = captionText();
    if (text === lastText) return;
    lastText = text;
    if (!text) {
      show("");
      return;
    }
    recent.push(text);
    if (recent.length > 6) recent.shift();
    const ticket = ++pending;
    // Rolling captions change word by word; wait for the line to settle.
    setTimeout(async () => {
      if (ticket !== pending || !enabled) return;
      const translated = await translate(text);
      if (ticket !== pending) return;
      show(translated === null ? (failed ? `⚠︎ ${failed}` : "") : translated);
    }, 250);
  };

  // Only the player is watched; YouTube keeps it across videos.
  let waitTimer = 0;
  const start = () => {
    if (observer || !enabled) return;
    const player = document.querySelector("#movie_player");
    if (!player) {
      clearTimeout(waitTimer);
      waitTimer = setTimeout(start, 1000);
      return;
    }
    observer = new MutationObserver(onChange);
    observer.observe(player, { subtree: true, childList: true, characterData: true });
  };
  const stop = () => {
    clearTimeout(waitTimer);
    observer?.disconnect();
    observer = null;
    lastText = "";
    pending += 1;
    overlay?.remove();
    overlay = null;
  };
  const apply = (value) => {
    enabled = value?.enabled === true;
    if (enabled) start(); else stop();
  };

  api.storage?.local?.get(KEY).then((stored) => apply(stored?.[KEY])).catch(() => {});
  api.storage?.onChanged?.addListener((changes, area) => {
    if (area === "local" && changes[KEY]) apply(changes[KEY].newValue);
  });
})();
