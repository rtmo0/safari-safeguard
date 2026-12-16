// Safe Guard keyboard shortcuts for web pages.
//
// Option-F        show hints on links and buttons; type a hint to click it
// Option-Shift-F  the same, but links open in a background tab
// Option-Y        copy the page address
// Option-Shift-Y  copy the page as a Markdown link
// Option-I        focus the first text field (again: the next one)
// Option-P        Picture in Picture for the video on the page
//
// Keys are read by physical position (event.code), so they work in any
// keyboard layout. Nothing fires while typing in a field. The shortcuts can
// be turned off in the Safe Guard popup (storage key safeguardKeyboardV1).

(() => {
  "use strict";

  const api = typeof browser !== "undefined" ? browser : chrome;
  if (window.top !== window || window.__safeguardKeyboard) return;
  window.__safeguardKeyboard = true;

  const SETTINGS_KEY = "safeguardKeyboardV1";
  const HINT_LETTERS = "SADFJKLEWCMPGHRUIO";
  const CLICKABLE = [
    "a[href]", "button", "summary", "select", "textarea",
    "input:not([type=hidden])",
    "[role=button]", "[role=link]", "[role=tab]", "[role=menuitem]", "[role=checkbox]", "[role=switch]",
    "[contenteditable=''], [contenteditable=true]",
    "[onclick]", "[tabindex]:not([tabindex='-1'])",
  ].join(",");

  let enabled = true;
  api.storage?.local?.get(SETTINGS_KEY).then((stored) => {
    if (stored && stored[SETTINGS_KEY] && stored[SETTINGS_KEY].enabled === false) enabled = false;
  }).catch(() => {});
  api.storage?.onChanged?.addListener((changes, area) => {
    if (area !== "local" || !changes[SETTINGS_KEY]) return;
    enabled = changes[SETTINGS_KEY].newValue?.enabled !== false;
    if (!enabled) hideHints();
  });

  const t = (key, fallback, substitutions) => {
    try {
      const message = api.i18n.getMessage(key, substitutions);
      if (message) return message;
    } catch {}
    return fallback;
  };

  const isEditable = (target) => {
    if (!target || !(target instanceof Element)) return false;
    if (target.isContentEditable) return true;
    const tag = target.tagName;
    if (tag === "TEXTAREA" || tag === "SELECT") return true;
    if (tag !== "INPUT") return false;
    return !["button", "submit", "reset", "checkbox", "radio", "range", "color", "file", "image"].includes((target.type || "").toLowerCase());
  };

  // MARK: Toast

  let toast = null;
  let toastTimer = 0;
  const showToast = (text) => {
    if (!document.body) return;
    if (!toast) {
      toast = document.createElement("div");
      toast.setAttribute("role", "status");
      Object.assign(toast.style, {
        position: "fixed", zIndex: "2147483647", left: "50%", bottom: "28px", transform: "translateX(-50%)",
        padding: "7px 14px", borderRadius: "10px", font: "600 13px -apple-system, system-ui, sans-serif",
        color: "#fff", background: "rgba(0,0,0,0.7)", backdropFilter: "blur(12px)", WebkitBackdropFilter: "blur(12px)",
        pointerEvents: "none", transition: "opacity 0.2s", opacity: "0", whiteSpace: "nowrap",
      });
    }
    const host = document.fullscreenElement || document.webkitFullscreenElement || document.body;
    if (toast.parentNode !== host) host.appendChild(toast);
    toast.textContent = text;
    toast.style.opacity = "1";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { if (toast) toast.style.opacity = "0"; }, 1400);
  };

  // MARK: Copy

  const copyText = async (text) => {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      Object.assign(area.style, { position: "fixed", opacity: "0", top: "0", left: "0" });
      document.documentElement.appendChild(area);
      area.select();
      let ok = false;
      try { ok = document.execCommand("copy"); } catch {}
      area.remove();
      return ok;
    }
  };

  const copyAddress = async (markdown) => {
    const raw = window.location.href;
    const url = window.__safeguardLinkCleaner?.cleanURL(raw) || raw;
    const title = (document.title || url).replace(/[\[\]]/g, (c) => `\\${c}`);
    const ok = await copyText(markdown ? `[${title}](${url})` : url);
    showToast(ok
      ? (markdown ? t("kb_copied_markdown", "Markdown link copied") : t("kb_copied", "Link copied"))
      : t("kb_copy_failed", "Could not copy"));
  };

  // MARK: Text fields

  let lastFocusedField = null;
  const focusNextField = () => {
    const fields = Array.from(document.querySelectorAll("input, textarea, [contenteditable=''], [contenteditable=true]"))
      .filter((el) => (el.tagName !== "INPUT" || isEditable(el)) && !el.disabled && isVisible(el));
    if (!fields.length) return;
    const index = lastFocusedField ? fields.indexOf(lastFocusedField) : -1;
    const next = fields[(index + 1) % fields.length];
    lastFocusedField = next;
    next.focus({ preventScroll: false });
    if (typeof next.select === "function" && next.value) next.select();
  };

  // MARK: Picture in Picture

  const togglePictureInPicture = async () => {
    const videos = Array.from(document.querySelectorAll("video")).filter((v) => v.readyState > 0);
    const current = document.pictureInPictureElement
      || videos.find((v) => v.webkitPresentationMode === "picture-in-picture");
    try {
      if (current) {
        if (document.exitPictureInPicture && document.pictureInPictureElement) await document.exitPictureInPicture();
        else current.webkitSetPresentationMode?.("inline");
        return;
      }
      const area = (v) => { const r = v.getBoundingClientRect(); return r.width * r.height; };
      const video = videos.sort((a, b) => Number(!b.paused) - Number(!a.paused) || area(b) - area(a))[0];
      if (!video) {
        showToast(t("kb_no_video", "No video on this page"));
        return;
      }
      video.disablePictureInPicture = false;
      if (video.requestPictureInPicture) await video.requestPictureInPicture();
      else video.webkitSetPresentationMode?.("picture-in-picture");
    } catch {
      showToast(t("kb_no_pip", "This video does not allow Picture in Picture"));
    }
  };

  // MARK: Link hints

  let hints = null; // { host, items: [{label, el, node}], typed, background }

  function isVisible(el) {
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) return false;
    if (rect.bottom < 0 || rect.right < 0 || rect.top > window.innerHeight || rect.left > window.innerWidth) return false;
    const style = getComputedStyle(el);
    return style.visibility !== "hidden" && style.display !== "none" && Number(style.opacity) > 0.05;
  }

  const isReachable = (el) => {
    const rect = el.getBoundingClientRect();
    const x = Math.min(Math.max(rect.left + Math.min(rect.width / 2, 12), 0), window.innerWidth - 1);
    const y = Math.min(Math.max(rect.top + rect.height / 2, 0), window.innerHeight - 1);
    const top = document.elementFromPoint(x, y);
    return !top || top === el || el.contains(top) || top.contains(el);
  };

  const makeLabels = (count) => {
    const letters = HINT_LETTERS.split("");
    let length = 1;
    while (letters.length ** length < count) length += 1;
    const labels = [];
    for (let i = 0; i < count; i += 1) {
      let n = i;
      let label = "";
      for (let j = 0; j < length; j += 1) {
        label = letters[n % letters.length] + label;
        n = Math.floor(n / letters.length);
      }
      labels.push(label);
    }
    return labels;
  };

  const showHints = (background) => {
    hideHints();
    const seen = new Set();
    const targets = [];
    for (const el of document.querySelectorAll(CLICKABLE)) {
      if (el.disabled || el.closest("[aria-hidden=true]") || !isVisible(el)) continue;
      // A link wrapping a button (or the reverse) gets one hint.
      const owner = el.parentElement?.closest(CLICKABLE);
      if (owner && seen.has(owner) && owner.getBoundingClientRect().width <= el.getBoundingClientRect().width + 4) continue;
      if (!isReachable(el)) continue;
      seen.add(el);
      targets.push(el);
      if (targets.length >= 600) break;
    }
    if (!targets.length) {
      showToast(t("kb_no_links", "Nothing to click here"));
      return;
    }
    const host = document.createElement("div");
    host.setAttribute("data-safeguard-hints", "");
    Object.assign(host.style, { position: "fixed", inset: "0", zIndex: "2147483647", pointerEvents: "none" });
    const root = host.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      .hint { position: fixed; padding: 1px 4px; border-radius: 4px; font: 700 11px/1.3 ui-monospace, Menlo, monospace;
              letter-spacing: 0.5px; color: #1d1d1f; background: #ffd60a; border: 1px solid rgba(0,0,0,0.35);
              box-shadow: 0 1px 3px rgba(0,0,0,0.3); white-space: nowrap; }
      .hint.bg { background: #64d2ff; }
      .hint b { color: rgba(29,29,31,0.4); font-weight: 700; }
      .hint.off { display: none; }`;
    root.appendChild(style);
    const labels = makeLabels(targets.length);
    const items = targets.map((el, index) => {
      const rect = el.getBoundingClientRect();
      const node = document.createElement("span");
      node.className = background ? "hint bg" : "hint";
      node.textContent = labels[index];
      node.style.left = `${Math.max(0, Math.min(rect.left - 4, window.innerWidth - 30))}px`;
      node.style.top = `${Math.max(0, Math.min(rect.top - 4, window.innerHeight - 18))}px`;
      root.appendChild(node);
      return { label: labels[index], el, node };
    });
    document.documentElement.appendChild(host);
    hints = { host, items, typed: "", background };
  };

  function hideHints() {
    if (!hints) return;
    hints.host.remove();
    hints = null;
  }

  const activate = (el, background) => {
    const link = el.closest("a[href]");
    if (background && link && /^https?:/i.test(link.href)) {
      api.runtime.sendMessage({ action: "safeguard:openLinkInBackground", url: link.href }).catch(() => {});
      return;
    }
    if (isEditable(el) || el.tagName === "SELECT") {
      el.focus();
      return;
    }
    el.focus?.({ preventScroll: true });
    el.click();
  };

  const typeHint = (letter) => {
    const typed = hints.typed + letter;
    const matching = hints.items.filter((item) => item.label.startsWith(typed));
    if (!matching.length) return;
    hints.typed = typed;
    for (const item of hints.items) {
      const match = item.label.startsWith(typed);
      item.node.classList.toggle("off", !match);
      if (match) {
        item.node.textContent = "";
        const done = document.createElement("b");
        done.textContent = typed;
        item.node.append(done, item.label.slice(typed.length));
      }
    }
    if (matching.length === 1 && matching[0].label === typed) {
      const { el } = matching[0];
      const background = hints.background;
      hideHints();
      activate(el, background);
    }
  };

  const onHintKey = (event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.code === "Escape") {
      hideHints();
      return;
    }
    if (event.code === "Backspace") {
      const typed = hints.typed.slice(0, -1);
      hints.typed = "";
      for (const item of hints.items) {
        item.node.classList.remove("off");
        item.node.textContent = item.label;
      }
      for (const letter of typed) typeHint(letter);
      return;
    }
    const match = /^Key([A-Z])$/.exec(event.code);
    if (match && HINT_LETTERS.includes(match[1])) typeHint(match[1]);
  };

  // MARK: Keys

  document.addEventListener("keydown", (event) => {
    if (!event.isTrusted) return;
    if (hints) {
      if (event.metaKey || event.ctrlKey) {
        hideHints();
        return;
      }
      onHintKey(event);
      return;
    }
    if (!enabled || !event.altKey || event.metaKey || event.ctrlKey || event.repeat) return;
    if (isEditable(event.target) || isEditable(document.activeElement)) return;
    let action = null;
    switch (event.code) {
      case "KeyF": action = () => showHints(event.shiftKey); break;
      case "KeyY": action = () => copyAddress(event.shiftKey); break;
      case "KeyI": if (!event.shiftKey) action = focusNextField; break;
      case "KeyP": if (!event.shiftKey) action = togglePictureInPicture; break;
      default: break;
    }
    if (!action) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    action();
  }, true);

  const cancel = () => hideHints();
  // Only the page itself scrolling moves the hints off their targets.
  window.addEventListener("scroll", cancel, { passive: true });
  window.addEventListener("resize", cancel, { passive: true });
  window.addEventListener("blur", cancel);
  document.addEventListener("mousedown", cancel, true);
  window.addEventListener("pagehide", cancel);
})();
