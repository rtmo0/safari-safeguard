// Safe Guard security warnings, in the page's top frame:
// - an address made to look like a well-known site (Cyrillic or digit look-alikes,
//   mixed alphabets, a bank's or store's name inside someone else's domain);
// - a password field on a page without encryption (http).
// The bar sits over the page in a closed shadow root; "Leave" goes back,
// "Trust This Site" stops warnings for the site. Off with "Warn about dangerous
// pages" in the popup.
(() => {
  "use strict";
  if (window.top !== window) return;
  const api = globalThis.browser || globalThis.chrome;
  if (!api || !api.storage || !location.hostname) return;

  const PRIVACY_KEY = "safeguard.privacy.v1";
  const TRUSTED_KEY = "safeguard.security.trusted.v1";

  // Sites people are tricked into "logging in" to.
  const BRANDS = {
    "apple.com": "Apple", "icloud.com": "iCloud", "google.com": "Google", "gmail.com": "Gmail",
    "youtube.com": "YouTube", "microsoft.com": "Microsoft", "live.com": "Microsoft", "outlook.com": "Outlook",
    "office.com": "Microsoft Office", "paypal.com": "PayPal", "amazon.com": "Amazon", "facebook.com": "Facebook",
    "instagram.com": "Instagram", "whatsapp.com": "WhatsApp", "telegram.org": "Telegram", "twitter.com": "X",
    "linkedin.com": "LinkedIn", "github.com": "GitHub", "netflix.com": "Netflix", "steampowered.com": "Steam",
    "steamcommunity.com": "Steam", "binance.com": "Binance", "coinbase.com": "Coinbase", "kraken.com": "Kraken",
    "metamask.io": "MetaMask", "blockchain.com": "Blockchain.com", "dropbox.com": "Dropbox", "yahoo.com": "Yahoo",
    "ebay.com": "eBay", "booking.com": "Booking.com", "airbnb.com": "Airbnb", "revolut.com": "Revolut",
    "wise.com": "Wise", "chase.com": "Chase", "bankofamerica.com": "Bank of America", "wellsfargo.com": "Wells Fargo",
    "wildberries.ru": "Wildberries", "ozon.ru": "Ozon", "avito.ru": "Avito", "gosuslugi.ru": "Госуслуги",
    "sberbank.ru": "Сбербанк", "sber.ru": "Сбер", "tbank.ru": "Т‑Банк", "tinkoff.ru": "Т‑Банк", "vtb.ru": "ВТБ",
    "alfabank.ru": "Альфа‑Банк", "yandex.ru": "Яндекс", "vk.com": "VK", "mail.ru": "Mail.ru",
    "nalog.gov.ru": "ФНС", "mos.ru": "mos.ru", "raiffeisen.ru": "Райффайзен", "gazprombank.ru": "Газпромбанк",
    "kaspi.kz": "Kaspi", "privatbank.ua": "ПриватБанк", "monobank.ua": "monobank",
  };
  // Names that mean someone else's domain is posing as this one when they appear in it.
  const SENSITIVE = new Set(["apple", "icloud", "paypal", "binance", "coinbase", "metamask", "gosuslugi",
    "sberbank", "tinkoff", "tbank", "alfabank", "revolut", "steamcommunity", "microsoft", "netflix",
    "wildberries", "kaspi", "privatbank", "monobank", "gazprombank", "raiffeisen", "blockchain", "kraken"]);
  // Domains the brands themselves use, and content networks that host them.
  const OWNED = ["sberbank-ast.ru", "icloud-content.com", "cdn-apple.com", "apple-dns.net", "apple-cloudkit.com",
    "apple-mapkit.com", "apple-livephotoskit.com", "akamaihd.net", "akamaized.net", "cloudfront.net",
    "fastly.net", "edgekey.net", "azureedge.net", "steamstatic.com", "paypal-community.com"];
  const SECOND_LEVEL = new Set(["co.uk", "com.ru", "gov.ru", "co.jp", "com.au", "com.br", "com.tr", "com.ua",
    "org.uk", "net.ru", "org.ru", "msk.ru", "spb.ru", "co.kz", "com.kz"]);

  // Letters that look like Latin ones, and digit swaps.
  const CONFUSABLE = {
    "а": "a", "в": "b", "е": "e", "ё": "e", "к": "k", "м": "m", "н": "h", "о": "o", "р": "p", "с": "c",
    "т": "t", "у": "y", "х": "x", "і": "i", "ї": "i", "ј": "j", "ѕ": "s", "ԁ": "d", "ɡ": "g", "ո": "n",
    "ο": "o", "α": "a", "ε": "e", "ι": "i", "κ": "k", "ν": "v", "ρ": "p", "τ": "t", "υ": "u", "χ": "x",
    "ӏ": "l", "ɩ": "i", "0": "o", "1": "l", "3": "e", "5": "s", "ı": "i", "ł": "l", "ß": "b",
  };
  const skeleton = (text) => {
    let out = "";
    for (const ch of text.normalize("NFKD").replace(/[̀-ͯ]/g, "")) out += CONFUSABLE[ch] || ch;
    return out.replace(/rn/g, "m").replace(/vv/g, "w").replace(/cl/g, "d");
  };
  // A 1 passes for an l or an i: b1nance, paypa1.
  const sameSkeleton = (label, brandSkeleton) => {
    const plain = skeleton(label);
    return plain === brandSkeleton || plain.replace(/l/g, "i") === brandSkeleton.replace(/l/g, "i")
      && /1/.test(label) && skeleton(label.replace(/1/g, "i")) === brandSkeleton;
  };

  // RFC 3492: the xn-- labels Safari shows as Latin.
  const decodePunycode = (input) => {
    const base = 36, tMin = 1, tMax = 26, skew = 38, damp = 700;
    const output = [];
    let i = 0, n = 128, bias = 72;
    let basic = input.lastIndexOf("-");
    if (basic < 0) basic = 0;
    for (let j = 0; j < basic; j += 1) output.push(input.charCodeAt(j));
    const adapt = (delta, points, first) => {
      let k = 0;
      delta = first ? Math.floor(delta / damp) : delta >> 1;
      delta += Math.floor(delta / points);
      for (; delta > ((base - tMin) * tMax) >> 1; k += base) delta = Math.floor(delta / (base - tMin));
      return Math.floor(k + ((base - tMin + 1) * delta) / (delta + skew));
    };
    for (let index = basic > 0 ? basic + 1 : 0; index < input.length;) {
      const oldi = i;
      for (let w = 1, k = base; ; k += base) {
        if (index >= input.length) return null;
        const code = input.charCodeAt(index++);
        const digit = code - 48 < 10 ? code - 22 : code - 65 < 26 ? code - 65 : code - 97 < 26 ? code - 97 : base;
        if (digit >= base) return null;
        i += digit * w;
        const t = k <= bias ? tMin : k >= bias + tMax ? tMax : k - bias;
        if (digit < t) break;
        w *= base - t;
      }
      const length = output.length + 1;
      bias = adapt(i - oldi, length, oldi === 0);
      n += Math.floor(i / length);
      i %= length;
      output.splice(i++, 0, n);
    }
    return String.fromCodePoint(...output);
  };
  const decodeLabel = (label) => label.startsWith("xn--") ? (decodePunycode(label.slice(4)) || label) : label;

  const registrable = (labels) => {
    const lastTwo = labels.slice(-2).join(".");
    return SECOND_LEVEL.has(lastTwo) ? labels.slice(-3) : labels.slice(-2);
  };

  function lookalike(host) {
    const ascii = host.toLowerCase().replace(/\.$/, "");
    if (/^[\d.]+$/.test(ascii) || ascii.includes(":")) return null;
    for (const brand of Object.keys(BRANDS).concat(OWNED)) {
      if (ascii === brand || ascii.endsWith("." + brand)) return null;
    }
    const labels = ascii.split(".").map(decodeLabel);
    const site = registrable(labels);
    const siteLabel = site[0] || "";
    const named = labels.slice(0, labels.length - site.length + 1);
    for (const [domain, name] of Object.entries(BRANDS)) {
      const brandLabel = domain.split(".")[0];
      const brandSkeleton = skeleton(brandLabel);
      // pаypal.com, paypa1.com, g00gle.com
      for (const label of named) {
        if (label !== brandLabel && sameSkeleton(label, brandSkeleton)) return { kind: "lookalike", name, domain };
      }
      if (!SENSITIVE.has(brandLabel)) continue;
      // paypal.com.verify.ru, paypal.com-secure.ru
      if (ascii.includes(domain + ".") || ascii.includes(domain + "-")) return { kind: "contains", name, domain };
      // apple-id.example.com, sberbank-online.ru; not apple.stackexchange.com or sberbank.com
      const parts = named.filter((label) => label.includes("-") || (label === siteLabel && label !== brandLabel))
        .flatMap((label) => label.split(/[-_]/));
      if (parts.some((part) => sameSkeleton(part, brandSkeleton))) return { kind: "contains", name, domain };
    }
    for (const label of labels) {
      if (/[a-z]/.test(label) && /[Ѐ-ӿͰ-Ͽ]/.test(label)) return { kind: "mixed" };
    }
    return null;
  }

  const t = (key, fallback, subs) => {
    try { return api.i18n.getMessage(key, subs) || fallback; } catch (_) { return fallback; }
  };

  let bar = null;
  function showBar(message, buttons) {
    if (bar) bar.remove();
    const host = document.createElement("safeguard-warning");
    const root = host.attachShadow({ mode: "closed" });
    root.innerHTML = `<style>
      :host { all: initial; position: fixed; inset: 0 0 auto 0; z-index: 2147483647; }
      .bar { display: flex; align-items: center; gap: 12px; padding: 10px 14px; background: #d70015; color: #fff;
        font: 13px/1.35 -apple-system, BlinkMacSystemFont, sans-serif; box-shadow: 0 2px 12px rgba(0,0,0,.3); }
      .text { flex: 1; } b { font-weight: 600; }
      button { font: inherit; font-size: 12px; border: 0; border-radius: 6px; padding: 5px 10px; cursor: default; }
      .primary { background: #fff; color: #d70015; font-weight: 600; } .plain { background: rgba(255,255,255,.2); color: #fff; }
    </style><div class="bar" role="alert"><svg width="18" height="18" viewBox="0 0 16 16" fill="none" stroke="#fff" stroke-width="1.5"><path d="M8 1.8 13.2 3.6V7.6C13.2 10.6 11 13 8 14.2 5 13 2.8 10.6 2.8 7.6V3.6Z"/><path d="M8 5v3.5M8 10.5v.5" stroke-linecap="round"/></svg><div class="text"></div></div>`;
    root.querySelector(".text").textContent = message;
    const row = root.querySelector(".bar");
    for (const button of buttons) {
      const element = document.createElement("button");
      element.className = button.primary ? "primary" : "plain";
      element.textContent = button.label;
      element.addEventListener("click", button.action);
      row.append(element);
    }
    bar = host;
    (document.documentElement || document).append(host);
  }

  const leave = () => {
    if (history.length > 1) history.back();
    else location.replace("about:blank");
  };

  async function main() {
    const stored = await api.storage.local.get([PRIVACY_KEY, TRUSTED_KEY]).catch(() => ({}));
    const settings = stored[PRIVACY_KEY] || {};
    if (settings.warnings === false) return;
    const site = location.hostname.toLowerCase().replace(/^www\./, "");
    const trusted = Array.isArray(stored[TRUSTED_KEY]) ? stored[TRUSTED_KEY] : [];
    if (trusted.some((entry) => site === entry || site.endsWith("." + entry))) return;
    const trust = async () => {
      const current = await api.storage.local.get(TRUSTED_KEY).catch(() => ({}));
      const list = Array.isArray(current[TRUSTED_KEY]) ? current[TRUSTED_KEY] : [];
      if (!list.includes(site)) list.push(site);
      await api.storage.local.set({ [TRUSTED_KEY]: list });
      if (bar) bar.remove();
      bar = null;
    };
    const buttons = [
      { label: t("security_leave", "Leave"), primary: true, action: leave },
      { label: t("security_trust", "Trust This Site"), action: () => { void trust(); } },
    ];

    const found = lookalike(location.hostname);
    if (found) {
      const message = found.kind === "mixed"
        ? t("security_mixed", "This address mixes Latin and Cyrillic letters to look like another site.")
        : found.kind === "contains"
          ? t("security_contains", `This is not ${found.name}: the address only contains its name. ${found.name} lives at ${found.domain}.`, [found.name, found.domain])
          : t("security_lookalike", `This address imitates ${found.name} (${found.domain}). It is a different site.`, [found.name, found.domain]);
      const show = () => showBar(message, buttons);
      if (document.documentElement) show();
      else document.addEventListener("readystatechange", show, { once: true });
      return;
    }

    const local = /^(localhost|.*\.local|.*\.lan|.*\.home\.arpa|\d+\.\d+\.\d+\.\d+|\[.*\])$/i.test(location.hostname);
    if (location.protocol === "http:" && !local) {
      let warned = false;
      const check = (event) => {
        const target = event && event.target;
        const field = target && target.matches && target.matches("input[type=password]")
          ? target : document.querySelector("input[type=password]");
        if (!field || warned) return;
        warned = true;
        showBar(t("security_http_password", "This page has no encryption: a password typed here can be read on the way."), buttons.slice(0, 1).concat([
          { label: t("security_open_https", "Open over HTTPS"), action: () => { location.replace(location.href.replace(/^http:/, "https:")); } },
        ]));
      };
      document.addEventListener("focusin", check, true);
      document.addEventListener("DOMContentLoaded", () => check(null), { once: true });
    }
  }

  void main();
})();
