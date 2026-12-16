// Safe Guard per-site look: dark theme, zoom and a readable system font,
// chosen in the popup's Page section and kept per host in
// storage key safeguardSiteStyleV1 { "<host>": { dark, zoom, font } }.

(() => {
  "use strict";

  const api = typeof browser !== "undefined" ? browser : chrome;
  if (window.top !== window || window.__safeguardSiteStyle) return;
  window.__safeguardSiteStyle = true;

  const KEY = "safeguardSiteStyleV1";
  const host = (location.hostname || "").replace(/^www\./, "");
  if (!host) return;

  let styleNode = null;

  const cssFor = (style) => {
    const parts = [];
    if (style.dark) {
      parts.push(`
        html { filter: invert(1) hue-rotate(180deg) contrast(0.92) !important; background: #fff !important; }
        img, video, picture, canvas, iframe, embed, object, svg image,
        [style*="background-image"], [style*="background: url"], [style*="background:url"] {
          filter: invert(1) hue-rotate(180deg) !important;
        }
        picture img, [style*="background-image"] img { filter: none !important; }`);
    }
    const zoom = Number(style.zoom);
    if (zoom && zoom !== 1) parts.push(`html { zoom: ${Math.min(Math.max(zoom, 0.5), 3)} !important; }`);
    if (style.font) {
      parts.push(`
        p, li, dd, dt, td, th, blockquote, figcaption, label, h1, h2, h3, h4, h5, h6, article, input, textarea {
          font-family: -apple-system, system-ui, "Helvetica Neue", sans-serif !important;
        }
        p, li, dd, blockquote { line-height: 1.55 !important; }`);
    }
    return parts.join("\n");
  };

  const apply = (style) => {
    const css = style ? cssFor(style) : "";
    if (!css) {
      styleNode?.remove();
      styleNode = null;
      return;
    }
    if (!styleNode) {
      styleNode = document.createElement("style");
      styleNode.setAttribute("data-safeguard-site-style", "");
    }
    styleNode.textContent = css;
    // Last in the document so it wins over the page's own rules.
    const parent = document.head || document.documentElement;
    if (parent && (styleNode.parentNode !== parent || styleNode !== parent.lastElementChild)) parent.appendChild(styleNode);
  };

  let current = null;
  api.storage?.local?.get(KEY).then((stored) => {
    current = stored?.[KEY]?.[host] || null;
    apply(current);
  }).catch(() => {});
  api.storage?.onChanged?.addListener((changes, area) => {
    if (area !== "local" || !changes[KEY]) return;
    current = changes[KEY].newValue?.[host] || null;
    apply(current);
  });
  // The page's own styles arrive after document_start; stay after them.
  document.addEventListener("DOMContentLoaded", () => { if (current) apply(current); });
})();
