// Safe Guard link cleaner.
//
// Right before a link is followed (click, middle click, context menu), the
// link is rewritten in place:
//  - redirect wrappers (google.com/url, l.facebook.com, vk.com/away.php, ...)
//    are replaced with the address they lead to, so the wrapper never sees
//    the visit;
//  - tracking parameters (utm_*, fbclid, gclid, yclid, ...) are dropped;
//  - the ping attribute (a beacon sent on click) is removed.
//
// Navigation-time cleaning by the filter lists keeps working as before; this
// adds what lists cannot see. keyboard.js uses cleanURL for copied
// addresses. Off switch: storage key safeguardLinkCleanerV1 { enabled }.

(() => {
  "use strict";

  const api = typeof browser !== "undefined" ? browser : chrome;
  if (window.__safeguardLinkCleaner) return;

  const SETTINGS_KEY = "safeguardLinkCleanerV1";

  const TRACKING_PARAMS = new Set([
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "ysclid",
    "igshid", "igsh", "mc_cid", "mc_eid", "_hsenc", "_hsmkt", "__hssc", "__hstc", "__hsfp",
    "hsctatracking", "mkt_tok", "oly_anon_id", "oly_enc_id", "vero_id", "vero_conv", "rb_clickid",
    "s_cid", "twclid", "ttclid", "wickedid", "_openstat", "srsltid", "ref_src", "ref_url",
  ]);
  const TRACKING_PREFIXES = ["utm_", "pk_", "mtm_"];
  // Parameters that mean tracking only on some sites.
  const SITE_PARAMS = [
    { host: /(^|\.)(youtube\.com|youtu\.be|music\.youtube\.com)$/, params: ["si", "pp", "feature"] },
    { host: /(^|\.)spotify\.com$/, params: ["si", "context"] },
    { host: /(^|\.)(twitter\.com|x\.com)$/, params: ["s", "t"] },
    { host: /(^|\.)instagram\.com$/, params: ["img_index"] },
    { host: /(^|\.)amazon\.[a-z.]+$/, params: ["ref", "ref_", "pd_rd_r", "pd_rd_w", "pd_rd_wg", "pf_rd_p", "pf_rd_r", "content-id", "psc"] },
    { host: /(^|\.)aliexpress\.(com|ru)$/, params: ["spm", "scm", "pvid", "algo_pvid", "algo_exp_id", "aff_platform", "sk", "aff_trace_key", "terminal_id"] },
  ];
  // Wrappers: host, path, and the query parameters that may hold the target.
  const WRAPPERS = [
    { host: /(^|\.)google\.[a-z.]+$/, path: /^\/url$/, params: ["q", "url"] },
    { host: /^(l|lm)\.facebook\.com$/, path: /^\/l\.php$/, params: ["u"] },
    { host: /^l\.instagram\.com$/, path: /^\/$/, params: ["u"] },
    { host: /^(m\.)?vk\.(com|ru)$/, path: /^\/away(\.php)?$/, params: ["to"] },
    { host: /(^|\.)youtube\.com$/, path: /^\/redirect$/, params: ["q"] },
    { host: /^out\.reddit\.com$/, path: /^\//, params: ["url"] },
    { host: /^steamcommunity\.com$/, path: /^\/linkfilter\/?$/, params: ["url", "u"] },
    { host: /(^|\.)duckduckgo\.com$/, path: /^\/l\/?$/, params: ["uddg"] },
    { host: /(^|\.)linkedin\.com$/, path: /^\/redir\/redirect\/?$/, params: ["url"] },
    { host: /^(www\.)?ok\.ru$/, path: /^\/dk$/, params: ["st.link"] },
    { host: /^away\.vk\.com$/, path: /^\/away(\.php)?$/, params: ["to"] },
    { host: /^click\.redditmail\.com$/, path: /^\//, params: ["url"] },
  ];

  const unwrap = (url) => {
    for (let depth = 0; depth < 3; depth += 1) {
      const wrapper = WRAPPERS.find((entry) => entry.host.test(url.hostname) && entry.path.test(url.pathname));
      if (!wrapper) return url;
      let next = null;
      for (const name of wrapper.params) {
        const value = url.searchParams.get(name);
        if (!value) continue;
        try {
          const candidate = new URL(value);
          if (candidate.protocol === "http:" || candidate.protocol === "https:") next = candidate;
        } catch {}
        if (next) break;
      }
      if (!next) return url;
      url = next;
    }
    return url;
  };

  const stripTracking = (url) => {
    if (!url.search) return url;
    const host = url.hostname.toLowerCase();
    const siteParams = new Set(SITE_PARAMS.filter((entry) => entry.host.test(host)).flatMap((entry) => entry.params));
    let changed = false;
    for (const name of Array.from(url.searchParams.keys())) {
      const lower = name.toLowerCase();
      if (TRACKING_PARAMS.has(lower) || siteParams.has(lower) || TRACKING_PREFIXES.some((prefix) => lower.startsWith(prefix))) {
        url.searchParams.delete(name);
        changed = true;
      }
    }
    if (changed && !url.searchParams.toString()) url.search = "";
    return url;
  };

  const cleanURL = (value) => {
    let url;
    try { url = new URL(value, document.baseURI); } catch { return value; }
    if (url.protocol !== "http:" && url.protocol !== "https:") return value;
    url = stripTracking(unwrap(url));
    return url.href;
  };

  window.__safeguardLinkCleaner = { cleanURL };

  let enabled = true;
  api.storage?.local?.get(SETTINGS_KEY).then((stored) => {
    if (stored?.[SETTINGS_KEY]?.enabled === false) enabled = false;
  }).catch(() => {});
  api.storage?.onChanged?.addListener((changes, area) => {
    if (area === "local" && changes[SETTINGS_KEY]) enabled = changes[SETTINGS_KEY].newValue?.enabled !== false;
  });

  const cleanLink = (event) => {
    if (!enabled || !event.isTrusted) return;
    const target = event.target instanceof Element ? event.target.closest("a[href], area[href]") : null;
    if (!target) return;
    if (target.hasAttribute("ping")) target.removeAttribute("ping");
    const href = target.href;
    if (typeof href !== "string" || !/^https?:/i.test(href)) return;
    const clean = cleanURL(href);
    if (clean !== href) target.href = clean;
  };
  for (const type of ["mousedown", "click", "auxclick", "contextmenu", "keydown"]) {
    document.addEventListener(type, (event) => {
      if (type === "keydown" && event.key !== "Enter") return;
      cleanLink(event);
    }, true);
  }
})();
