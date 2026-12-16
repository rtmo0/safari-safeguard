(function (browser) {
  'use strict';

  /**
   * @file Contains the implementation of the content script.
   *
   * protectStyleElementContent is adapted from AdGuard SafariConverterLib's
   * extension (GPL-3.0).
   */
  /**
   * Protects specified style element from changes to the current document
   * Add a mutation observer, which is adds our rules again if it was removed
   *
   * @param {HTMLElement} protectStyleEl protected style element.
   */
  const protectStyleElementContent = protectStyleEl => {
    const {
      MutationObserver
    } = window;
    if (!MutationObserver) {
      return;
    }
    // Observer, which observe protectStyleEl inner changes, without deleting
    // styleEl.
    const innerObserver = new MutationObserver(mutations => {
      for (let i = 0; i < mutations.length; i += 1) {
        const m = mutations[i];
        if (protectStyleEl.hasAttribute('mod') && protectStyleEl.getAttribute('mod') === 'inner') {
          protectStyleEl.removeAttribute('mod');
          break;
        }
        protectStyleEl.setAttribute('mod', 'inner');
        let isProtectStyleElModified = false;
        // There are two mutually exclusive situations:
        //
        // 1. There were changes to the inner text of protectStyleEl.
        // 2. The whole "text" element of protectStyleEl was removed.
        if (m.removedNodes.length > 0) {
          for (let j = 0; j < m.removedNodes.length; j += 1) {
            isProtectStyleElModified = true;
            protectStyleEl.appendChild(m.removedNodes[j]);
          }
        } else if (m.oldValue) {
          isProtectStyleElModified = true;
          // eslint-disable-next-line no-param-reassign
          protectStyleEl.textContent = m.oldValue;
        }
        if (!isProtectStyleElModified) {
          protectStyleEl.removeAttribute('mod');
        }
      }
    });
    innerObserver.observe(protectStyleEl, {
      childList: true,
      characterData: true,
      subtree: true,
      characterDataOldValue: true
    });
  };
  const MessageType = { InitContentScript: "InitContentScript" };

  /**
   * @file Content script for the WebExtension.
   *
   * This script runs in the context of a frame, and it's responsible for:
   * - Notifying the background script that the frame is available.
   * - Exposing content script to other scripts in the ISOLATED world, so that
   *   they were used by scripts injected by `browser.scripting.executeScript`.
   */
  if (!browser || !browser.runtime || !browser.runtime.sendMessage) return;
  // Cloudflare's "Verify you are human" managed-challenge interstitial and its
  // Turnstile widget frame are sensitive to same-page URL rewrites. The Scripts
  // extension runs at document_start in every frame, including the Turnstile
  // iframe served from challenges.cloudflare.com. Rewriting its URL makes
  // Cloudflare treat the verification as tampered and reload the challenge
  // page in a loop (issue #476). Detect these contexts early and bail out so
  // the extension is effectively absent on challenge pages.
  let cloudflareChallengeContext = false;
  const cloudflareChallengeTitleRegex = /just a moment|verifying you are human|attention required|enable cookies/i;
  const cloudflareChallengeTitle = title => cloudflareChallengeTitleRegex.test(title || "");
  const markCloudflareChallenge = () => {
    if (cloudflareChallengeContext) return;
    cloudflareChallengeContext = true;
    console.info("[SafeGuard] Cloudflare challenge context detected — skipping content script.");
  };
  const isCloudflareChallengeFrameNow = () => {
    try {
      const host = window.location && typeof window.location.hostname === "string" ? window.location.hostname : "";
      const path = window.location && typeof window.location.pathname === "string" ? window.location.pathname : "";
      if (host === "challenges.cloudflare.com" || host.endsWith(".challenges.cloudflare.com")) return true;
      if (path.startsWith("/cdn-cgi/challenge")) return true;
    } catch (_) {}
    return false;
  };
  if (isCloudflareChallengeFrameNow()) {
    markCloudflareChallenge();
    return;
  }
  // Check markup only before applying a local payload or rewriting the URL.
  // Neither action needs an observer watching every parsing mutation.
  // Match interstitial challenge containers only: normal sites embed Turnstile
  // (challenges.cloudflare.com) and passive Cloudflare precursor scripts
  // (/cdn-cgi/challenge-platform/scripts/precursor/) outside any challenge page.
  const isCloudflareChallenge = (checkMarkup = false) => {
    if (!cloudflareChallengeContext && (isCloudflareChallengeFrameNow()
      || cloudflareChallengeTitle(document.title)
      || (checkMarkup && document.querySelector('#challenge-form,#challenge-stage,#challenge-runner')))) {
      markCloudflareChallenge();
    }
    return cloudflareChallengeContext;
  };
  /**
   * Applies a payload in this frame when the background page could not, which
   * is the case for blank frames and preloaded tabs.
   *
   * @param configuration Payload from the native handler.
   */
  const SCRIPTLET_RETRY_DELAYS_MS = [0, 50, 150, 400, 1000, 2500];
  const MAIN_PROCEDURAL_RE = /"type"\s*:\s*"matches-(?:prop|property)"/;
  const retryBackgroundInjection = async (action, key, items, updateItems) => {
    for (const delay of SCRIPTLET_RETRY_DELAYS_MS) {
      if (delay) await new Promise(resolve => setTimeout(resolve, delay));
      const response = await browser.runtime.sendMessage({ action, [key]: items }).catch(() => null);
      if (response?.injected) return;
      if (updateItems) items = updateItems(response, items);
    }
  };
  const requestScriptletInjection = scriptlets => retryBackgroundInjection(
    'safeguard:injectScriptlets',
    'scriptlets',
    scriptlets,
    (response, current) => (Array.isArray(response?.failedScriptlets) ? response.failedScriptlets : current)
  );
  const requestProceduralInjection = procedural => retryBackgroundInjection('safeguard:injectProcedural', 'procedural', procedural);
  // Set once this frame's styles live in the page itself. Those survive a bfcache
  // restore, so they must not be restored again.
  let pageStyleApplied = false;
  const applyConfiguration = configuration => {
    try {
      const selectors = configuration.css || [];
      const styles = configuration.styles || [];
      if (selectors.length > 0 || styles.length > 0) {
        const style = document.createElement('style');
        style.setAttribute('type', 'text/css');
        style.textContent = [...styles, ...selectors.map(selector => `${selector} { display: none !important; }`)].join('\n');
        (document.head || document.documentElement).appendChild(style);
        protectStyleElementContent(style);
        pageStyleApplied = true;
      }
      const procedural = configuration.procedural || [];
      if (procedural.length > 0) {
        const isolated = [];
        const main = [];
        for (const rule of procedural) (MAIN_PROCEDURAL_RE.test(rule) ? main : isolated).push(rule);
        const hasLocal = window.wbeProcedural && typeof window.wbeProcedural.apply === 'function';
        if (hasLocal && isolated.length > 0) {
          window.wbeProcedural.apply(isolated);
        }
        const pendingProcedural = hasLocal ? main : procedural;
        if (pendingProcedural.length > 0 && location.protocol.startsWith('http')) {
          void requestProceduralInjection(pendingProcedural);
        }
      }
      const scriptlets = configuration.scriptlets || [];
      // Only the background can run scriptlets past the page's CSP. A page
      // that loaded before joining its tab is asked back once it has joined;
      // blank frames cannot be targeted at all (WebKit bug 296702).
      if (scriptlets.length > 0 && location.protocol.startsWith('http')) {
        void requestScriptletInjection(scriptlets);
      }
    } catch (error) {
      console.error(`[SafeGuard] Failed to apply configuration in content script: ${(error && error.stack) || error}`);
    }
  };
  /**
   * Main entry point function for the content script.
   *
   * This function:
   * 1. Notifies the background page of the page that is loading. Background page
   *    will handle this event and insert necessary CSS and JS to this frame.
   * 2. When the background page responds, cancels any delayed events and flushes
   *    captured events.
   */
  let initializationStatePromise;
  const INIT_RETRY_DELAYS_MS = [250, 1000, 3000];
  const stateFromInitResponse = response => {
    if (response && response.state === "error") {
      return Promise.resolve(true);
    }
    // Every InitContentScript response carries native state; treat a
    // response without it as unknown and leave the page alone.
    return Promise.resolve(!(response && typeof response.disabled === "boolean"
      && typeof response.paused === "boolean")
      || response.disabled || response.paused);
  };
  const main = async () => {
    if (isCloudflareChallenge()) return;
    const message = {
      type: MessageType.InitContentScript,
      // Keep cached scriptlets independent of userscript hydration in every frame.
      includeUserScripts: false
    };
    // A failed lookup (native timeout, background waking up) is not a
    // disabled site; retry it so the document still gets its rules.
    const requestInitialization = async () => {
      for (let attempt = 0; ; attempt += 1) {
        const response = await browser.runtime.sendMessage(message).catch(error => ({
          type: MessageType.InitContentScript,
          state: "error",
          error: String(error && error.message ? error.message : error)
        }));
        if (!(response && response.state === "error")
          || attempt >= INIT_RETRY_DELAYS_MS.length
          || isCloudflareChallenge()) {
          return response;
        }
        await new Promise(resolve => setTimeout(resolve, INIT_RETRY_DELAYS_MS[attempt]));
      }
    };
    const configPromise = requestInitialization();
    initializationStatePromise = configPromise.then(stateFromInitResponse);
    const response = await configPromise;
    if (response?.userScriptsActive === true
      && !window.safeguardUserscriptInjectorHasRun
      && /^https?:$/.test(location.protocol)
      && !isCloudflareChallenge()) {
      void browser.runtime.sendMessage({ action: "safeguard:ensureUserscriptInjector" }).catch(() => {});
    }
    if (await initializationStatePromise) {
      if (window.top === window && response && (response.disabled === true || response.paused === true)) {
        try { localStorage.removeItem('__safeguard_scriptlets_v1'); } catch (_) {}
      }
      return;
    }
    if (window.top === window && /(^|\.)youtube\.com$/.test(window.location.hostname)) {
      const requestQuality = () => {
        void browser.runtime.sendMessage({ action: 'safeguard:youtubeQuality' }).catch(() => {});
      };
      document.addEventListener('playing', event => {
        if (event.target.matches?.('video.html5-main-video')) requestQuality();
      }, true);
      document.addEventListener('yt-navigate-finish', requestQuality);
      if (document.querySelector('video.html5-main-video')?.readyState >= 2) requestQuality();
    }
    // If the background page returned payload with configuration, it means
    // that it cannot apply it on its own and commands the content script
    // to do that.
    if (response?.payload && !isCloudflareChallenge(true)) {
      applyConfiguration(response.payload);
    }
  };
  /**
   * WebKit drops the sheets the background inserted when a page leaves through a
   * cross-site commit, so a bfcache restore comes back unstyled. Ask the background
   * to insert them again. The background answers from native state, so a site
   * disabled or paused while the page was cached stays unstyled.
   */
  let frameStylesRestore;
  const frameStylesApplied = () => getComputedStyle(document.documentElement).getPropertyValue('--safeguard-frame-styles').trim() !== '';
  const restoreFrameStyles = () => {
    if (!frameStylesRestore) {
      frameStylesRestore = (async () => {
        for (let attempt = 0; ; attempt += 1) {
          if (pageStyleApplied || frameStylesApplied() || isCloudflareChallenge(true)) return;
          const response = await browser.runtime.sendMessage({ action: 'safeguard:restoreFrameStyles' })
            .catch(error => ({ state: 'error', error: String(error && error.message ? error.message : error) }));
          if (!(response && response.state === 'error') || attempt >= INIT_RETRY_DELAYS_MS.length) return;
          await new Promise(resolve => setTimeout(resolve, INIT_RETRY_DELAYS_MS[attempt]));
        }
      })().finally(() => {
        frameStylesRestore = undefined;
      });
    }
    return frameStylesRestore;
  };
  let topFrameMessageListener = null;
  if (window.top === window && browser.runtime.onMessage && typeof browser.runtime.onMessage.addListener === 'function') {
    // The readable text of the page for the AI assistant: the article or main
    // region when the page marks one, else the whole body.
    const extractPageText = () => {
      const candidates = ['article', 'main', '[role="main"]', '#content', '.post', '.article'];
      let root = null;
      for (const selector of candidates) {
        const el = document.querySelector(selector);
        if (el && (el.innerText || '').trim().length > 500) { root = el; break; }
      }
      root = root || document.body;
      const text = root ? (root.innerText || '') : '';
      return text.replace(/\n{3,}/g, '\n\n').trim();
    };
    topFrameMessageListener = (message, _sender, sendResponse) => {
      if (message && message.type === 'safeguard:page:extract') {
        const selection = typeof window.getSelection === 'function' ? String(window.getSelection() || '').trim() : '';
        const payload = { ok: true, title: document.title || '', url: location.href, text: extractPageText(), selection };
        if (typeof sendResponse === 'function') {
          sendResponse(payload);
          return true;
        }
        return Promise.resolve(payload);
      }
      if (message && message.type === 'safeguard:pageSupportProbe') {
        const payload = {
          ok: true,
          host: typeof location !== 'undefined' && typeof location.hostname === 'string' ? location.hostname : '',
          protocol: typeof location !== 'undefined' && typeof location.protocol === 'string' ? location.protocol : '',
          visible: typeof document !== 'undefined' ? document.visibilityState === 'visible' : undefined,
          hasFocus: typeof document !== 'undefined' && typeof document.hasFocus === 'function' ? document.hasFocus() : undefined
        };
        if (typeof sendResponse === 'function') {
          sendResponse(payload);
          return true;
        }
        return Promise.resolve(payload);
      }
    };
    browser.runtime.onMessage.addListener(topFrameMessageListener);
    window.addEventListener('pagehide', () => {
      globalThis.__safeguardLastContextMenuTarget = null;
      if (typeof browser.runtime.onMessage.removeListener === 'function') {
        browser.runtime.onMessage.removeListener(topFrameMessageListener);
      }
    });
  }
  if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
    document.addEventListener('contextmenu', event => {
      globalThis.__safeguardLastContextMenuTarget = typeof Element !== 'undefined' && event.target instanceof Element ? event.target : null;
    }, { capture: true, passive: true });

    const parseFilterSubscriptionHref = rawHref => {
      if (typeof rawHref !== 'string' || !rawHref) return null;
      const normalized = rawHref
        .trim()
        .replace(/&amp;(?=(?:location|url|title|requiresLocation|requiresTitle)=)/gi, '&');
      if (!normalized) return null;
      let parsed;
      try {
        parsed = new URL(normalized);
      } catch (_) {
        return null;
      }
      const protocol = parsed.protocol.toLowerCase();
      let acceptsURLAlias = false;
      if (protocol === 'http:' || protocol === 'https:') {
        const trimmedPath = parsed.pathname.replace(/^\/+|\/+$/g, '');
        if (parsed.hostname.toLowerCase() !== 'subscribe.adblockplus.org' || trimmedPath !== '') {
          return null;
        }
      } else if (protocol === 'abp:' || protocol === 'ubo:' || protocol === 'adguard:') {
        if (!/^(?:abp|ubo|adguard):\/*subscribe\/*\?/i.test(normalized)) return null;
      } else if (protocol === 'safeguard:') {
        if (!/^safeguard:\/*subscribe\/*\?/i.test(normalized)) return null;
        acceptsURLAlias = true;
      } else {
        return null;
      }
      const getParam = name => {
        for (const [k, v] of parsed.searchParams.entries()) {
          if (k.toLowerCase() === name) return v;
        }
        return null;
      };
      const rawLocation = getParam('location') ?? (acceptsURLAlias ? getParam('url') : null);
      if (typeof rawLocation !== 'string' || !rawLocation.trim()) return null;
      let targetURL;
      try {
        targetURL = new URL(rawLocation.trim());
      } catch (_) {
        return null;
      }
      if (targetURL.protocol !== 'https:' && targetURL.protocol !== 'http:') return null;
      if (!targetURL.hostname || targetURL.hostname.toLowerCase() === 'subscribe.adblockplus.org') return null;
      if (/\.(?:user\.js|m?js|cjs)$/i.test(targetURL.pathname)) return null;
      const rawTitle = getParam('title');
      const title = typeof rawTitle === 'string'
        ? rawTitle.replace(/[\r\n]+/g, ' ').trim().slice(0, 200)
        : '';
      return { location: targetURL.href, title };
    };

    const buildSubscriptionAppURL = ({ location, title }) => {
      const params = new URLSearchParams();
      params.set('location', location);
      if (title) params.set('title', title);
      return `safeguard://subscribe?${params.toString()}`;
    };

    if (/^https?:$/i.test(window.location?.protocol || '')) {
      document.addEventListener('click', event => {
        if (!event || event.isTrusted !== true || event.button !== 0) return;
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.defaultPrevented) return;
        const target = typeof Element !== 'undefined' && event.target instanceof Element
          ? event.target.closest('a[href]')
          : null;
        if (!target) return;
        const href = typeof target.href === 'string' && target.href
          ? target.href
          : (typeof target.getAttribute === 'function' ? target.getAttribute('href') : '');
        const subscription = parseFilterSubscriptionHref(href);
        if (!subscription) return;
        event.preventDefault();
        event.stopPropagation();
        const fallbackURL = buildSubscriptionAppURL(subscription);
        browser.runtime.sendMessage({
          action: 'safeguard:openFilterSubscription',
          location: subscription.location,
          title: subscription.title
        }).then(response => {
          if (!response || (response.ok !== true && response.error !== 'Rate limited')) {
            window.location.href = fallbackURL;
          }
        }).catch(() => {
          window.location.href = fallbackURL;
        });
      }, { capture: true });
    }
  }
  window.addEventListener('pageshow', event => {
    if (!event.persisted) return;
    if (topFrameMessageListener) browser.runtime.onMessage.addListener(topFrameMessageListener);
    void restoreFrameStyles();
  });
  // Execute the main function and catch any runtime errors.
  main().catch(error => {
    console.error(`[SafeGuard] Error in content script: ${(error && error.stack) || error}`);
  });
  // Best-effort top-frame URL cleanup fallback for Safari builds where
  // declarativeNetRequest redirect/queryTransform does not run for main_frame
  // requests. The background page uses the same generated $removeparam rules as
  // the DNR installer, then this content script strips tracking parameters in-place
  // via history.replaceState as early as Safari allows content scripts to run
  // without triggering a document reload or navigation loop.
  //
  // Skipped on whitelisted sites: URL modification is detectable by anti-adblock
  // walls even when content blockers are off (issue #445).
  (async () => {
    try {
      // Never rewrite Cloudflare challenge pages: stripping the challenge token
      // or redirecting mid-verification makes the interstitial reload in a loop
      // (issue #476).
      if (window.top !== window) return;
      if (await (initializationStatePromise || Promise.resolve(false))) return;
      if (isCloudflareChallenge()) return;
      if (!window.location.search) return;
      if (!/^https?:/i.test(window.location.href)) return;
      if (typeof browser === "undefined" || !browser.runtime || !browser.runtime.sendMessage) return;
      const originalURL = window.location.href;
      const response = await browser.runtime.sendMessage({
        action: "safeguard:getCleanURL",
        url: originalURL
      });
      const cleanUrl = response && typeof response.cleanUrl === "string" ? response.cleanUrl : "";
      if (cleanUrl && cleanUrl !== originalURL && window.location.href === originalURL) {
        if (isCloudflareChallenge(true)) return;
        console.info("[SafeGuard] Removing tracking parameters:", window.location.href, "→", cleanUrl);
        if (typeof history !== "undefined" && typeof history.replaceState === "function") {
          history.replaceState(history.state, "", cleanUrl);
        }
      }
    } catch (error) {
      console.warn("[SafeGuard] URL cleanup fallback failed:", error);
    }
  })();
})(typeof browser === "undefined" ? undefined : browser);

// Safe Guard media controls: playback speed and volume boost for the video and
// audio on a page, driven by the popup and by keyboard shortcuts:
//   Option-.  faster    Option-,  slower    Option-0  normal speed
// Runs in every frame; only frames that hold media answer the popup.
(() => {
  "use strict";
  if (window.__safeguardMediaControls) return;
  window.__safeguardMediaControls = true;

  const api = typeof browser !== "undefined" ? browser : chrome;
  const MIN_RATE = 0.25;
  const MAX_RATE = 4;
  const RATE_STEP = 0.25;
  const MAX_BOOST = 4;

  // The speed the user chose here; new media elements (next video, ads) get it too.
  let chosenRate = null;
  let boost = 1;
  const boosted = new WeakMap(); // media element -> { context, gain }
  let toast = null;
  let toastTimer = null;

  const mediaElements = () => Array.from(document.querySelectorAll("video, audio"));

  // The element the user most likely means: playing first, then the largest on screen.
  const primaryMedia = () => {
    const all = mediaElements().filter((el) => el.readyState > 0 || el.currentSrc);
    if (all.length === 0) return null;
    const area = (el) => {
      const rect = el.getBoundingClientRect();
      return Math.max(0, rect.width) * Math.max(0, rect.height);
    };
    return all.sort((a, b) => (Number(!b.paused) - Number(!a.paused)) || (area(b) - area(a)))[0];
  };

  const clampRate = (rate) => Math.min(MAX_RATE, Math.max(MIN_RATE, Math.round(rate / RATE_STEP) * RATE_STEP));

  const setRate = (rate) => {
    chosenRate = clampRate(rate);
    for (const el of mediaElements()) {
      el.playbackRate = chosenRate;
    }
    showToast(`${formatRate(chosenRate)}×`);
    return chosenRate;
  };

  const formatRate = (rate) => (Number.isInteger(rate) ? rate.toFixed(1) : String(rate));

  // Web Audio routes a cross-origin element without CORS to silence, so the
  // boost is offered only where the page may read the media.
  const canBoost = (el) => {
    if (!el) return false;
    const src = el.currentSrc || el.src || "";
    if (!src || src.startsWith("blob:") || src.startsWith("data:")) return true;
    try {
      return new URL(src, location.href).origin === location.origin || Boolean(el.crossOrigin);
    } catch {
      return false;
    }
  };

  const setBoost = (value) => {
    const el = primaryMedia();
    if (!canBoost(el)) return { ok: false, error: "unsupported" };
    boost = Math.min(MAX_BOOST, Math.max(1, Number(value) || 1));
    let chain = boosted.get(el);
    if (!chain) {
      if (boost === 1) return { ok: true, boost };
      const AudioContextClass = window.AudioContext || window.webkitAudioContext;
      if (!AudioContextClass) return { ok: false, error: "unsupported" };
      const context = new AudioContextClass();
      const source = context.createMediaElementSource(el);
      const gain = context.createGain();
      source.connect(gain).connect(context.destination);
      chain = { context, gain };
      boosted.set(el, chain);
    }
    chain.gain.gain.value = boost;
    if (chain.context.state === "suspended") chain.context.resume().catch(() => {});
    showToast(`${Math.round(boost * 100)}%`);
    return { ok: true, boost };
  };

  const state = () => {
    const el = primaryMedia();
    if (!el) return null;
    return {
      hasMedia: true,
      kind: el.tagName.toLowerCase(),
      rate: el.playbackRate,
      boost,
      canBoost: canBoost(el),
      paused: el.paused,
      top: window === window.top,
    };
  };

  const showToast = (text) => {
    const el = primaryMedia();
    if (!el || !document.body) return;
    if (!toast) {
      toast = document.createElement("div");
      toast.setAttribute("aria-live", "polite");
      Object.assign(toast.style, {
        position: "fixed", zIndex: "2147483647", padding: "6px 12px", borderRadius: "10px",
        font: "600 15px -apple-system, system-ui, sans-serif", color: "#fff",
        background: "rgba(0,0,0,0.62)", backdropFilter: "blur(12px)", WebkitBackdropFilter: "blur(12px)",
        pointerEvents: "none", transition: "opacity 0.2s", opacity: "0",
      });
    }
    // Fullscreen hides everything outside the fullscreen element.
    const host = document.fullscreenElement || document.webkitFullscreenElement || document.body;
    if (toast.parentNode !== host) host.appendChild(toast);
    const rect = el.getBoundingClientRect();
    toast.style.left = `${Math.max(8, rect.left + 16)}px`;
    toast.style.top = `${Math.max(8, rect.top + 16)}px`;
    toast.textContent = text;
    toast.style.opacity = "1";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { if (toast) toast.style.opacity = "0"; }, 900);
  };

  const isEditable = (target) => {
    if (!target || !(target instanceof Element)) return false;
    if (target.isContentEditable) return true;
    const tag = target.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
  };

  document.addEventListener("keydown", (event) => {
    if (!event.altKey || event.metaKey || event.ctrlKey || isEditable(event.target)) return;
    const el = primaryMedia();
    if (!el) return;
    let next = null;
    if (event.code === "Period") next = el.playbackRate + RATE_STEP;
    else if (event.code === "Comma") next = el.playbackRate - RATE_STEP;
    else if (event.code === "Digit0") next = 1;
    if (next === null) return;
    event.preventDefault();
    event.stopPropagation();
    setRate(next);
  }, true);

  // Tell the background whether this frame is making sound, for the popup's
  // "Playing" list (Safari does not report tab.audible).
  // Every change is reported (debounced): the background forgets a tab when
  // its address changes, and a single-page site keeps playing after that.
  let reportedPlaying = false;
  let reportTimer = null;
  const reportPlaying = () => {
    clearTimeout(reportTimer);
    reportTimer = setTimeout(() => {
      reportedPlaying = mediaElements().some((el) => !el.paused && !el.ended && !el.muted && el.volume > 0);
      api.runtime.sendMessage({ action: "safeguard:mediaPlaying", playing: reportedPlaying }).catch(() => {});
    }, 300);
  };
  for (const type of ["play", "pause", "ended", "volumechange"]) {
    document.addEventListener(type, (event) => {
      if (event.target instanceof HTMLMediaElement) reportPlaying();
    }, true);
  }
  if (window === window.top) {
    window.addEventListener("pagehide", () => {
      if (reportedPlaying) api.runtime.sendMessage({ action: "safeguard:mediaPlaying", playing: false }).catch(() => {});
      reportedPlaying = false;
    });
  }

  // Players reset the rate on a new video; keep the one the user picked.
  document.addEventListener("play", (event) => {
    const el = event.target;
    if (chosenRate !== null && el instanceof HTMLMediaElement && el.playbackRate !== chosenRate) {
      el.playbackRate = chosenRate;
    }
  }, true);

  api.runtime.onMessage.addListener((message) => {
    if (!message || typeof message.type !== "string" || !message.type.startsWith("safeguard:media:")) return undefined;
    // Frames without media stay silent so the frame with the player answers.
    if (!primaryMedia()) return undefined;
    switch (message.type) {
      case "safeguard:media:get":
        return Promise.resolve(state());
      case "safeguard:media:setRate":
        setRate(Number(message.rate) || 1);
        return Promise.resolve(state());
      case "safeguard:media:setBoost": {
        const result = setBoost(message.boost);
        return Promise.resolve({ ...state(), ...result });
      }
      case "safeguard:media:pauseAll":
        for (const el of mediaElements()) el.pause();
        return Promise.resolve(state());
      default:
        return undefined;
    }
  });
})();
