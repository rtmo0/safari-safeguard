// Tests for popup.js: tab targeting (#1113), userscript/zapper/noAutoplay/cosmetic/filter
// site state, whole-site switch, batched getPopupState, tab following, and pause modes (#1227).
//
// Run: node scripts/test_popup.mjs

import assert from "node:assert/strict";
import vm from "node:vm";
import {
  createFakeTimers,
  createSuite,
  deferred,
  makeFakeElement as makeElement,
  readRepo,
  settle,
} from "./helpers/extension-harness.mjs";

const suite = createSuite("popup checks");
const { check } = suite;

const rawPopupSource = readRepo("SafeGuard Extension", "Resources", "pages", "popup", "popup.js");
{
  const source = rawPopupSource.slice(rawPopupSource.indexOf("function directMediaInPage("), rawPopupSource.indexOf("async function setupDirectMedia("));
  const location = new URL("https://media.example/watch");
  const player = (currentSrc, extra = {}) => ({ currentSrc, ...extra });
  const players = [player("/video.mp4?token=private"), player("/video.mp4?token=private"),
    player("blob:https://media.example/123"), player("https://other.example/song.mp3"),
    player("/live.m3u8"), player("/movie.mpd"), player("/protected.mp4", { mediaKeys: {} }),
    player("/blocked.mp4", { controlsList: { contains: () => true } }), player("/track.m4a")];
  const clicks = [];
  const run = vm.runInNewContext(`(${source})`, { location, URL, document: {
    baseURI: location.href, querySelectorAll: () => players,
    createElement: () => ({ click() { clicks.push([this.href, this.download]); } }),
  } });
  const found = run(location.href, null);
  assert.deepEqual(Array.from(found.files, f => f.format), ["MP4", "M4A"]);
  assert.equal(found.stream && found.remote, true);
  assert.equal(JSON.stringify(found).includes("private"), false);
  assert.equal(clicks.length, 0);
  assert.equal(run(location.href, found.files[0]).requested, true);
  assert.deepEqual(clicks, [["https://media.example/video.mp4?token=private", ""]]);
  run("https://media.example/old", found.files[0]);
  players.splice(0, 2);
  run(location.href, found.files[0]);
  assert.equal(clicks.length, 1);
}
// Run the imported privacy helpers in the same browser sandbox as popup.js.
const privacySource = readRepo("SafeGuard Extension", "Resources", "privacy-core.js");
const instrumentedPopup = rawPopupSource.replace(
  /^import (\{.*\}) from '\.\.\/\.\.\/privacy-core\.js';/m,
  (_, names) => `const ${names} = (() => {
${privacySource.replace(/^export /gm, "")}
return ${names}; })();`,
).replace(
  "const load = refreshUi();",
  "const load = globalThis.__popupLoadPromise = refreshUi();",
);

function makeFakeElement(...args) {
  const element = makeElement(...args);
  element.style.setProperty = (key, value) => { element.style[key] = value; };
  element.style.removeProperty = (key) => { delete element.style[key]; };
  return element;
}

const POPUP_IDS = [
  "blocking-status", "enable-toggle", "site-enabled-toggle", "userscripts-site-toggle", "error",
  "filter-update-status", "no-autoplay-enabled-toggle", "no-autoplay-site-row", "no-autoplay-site-toggle",
  "autoplay-override-meta", "autoplay-override-text", "autoplay-override-reset", "filter-lists-section",
  "filter-lists-toggle", "filter-lists-panel", "filter-lists-count", "filter-lists-mode-label",
  "filter-lists-mode", "filter-lists-list", "filter-lists-empty", "cosmetic-site-row", "cosmetic-site-toggle",
  "cosmetic-override-meta", "cosmetic-override-text", "cosmetic-override-reset", "site-overrides-footer",
  "site-overrides-summary", "open-site-overrides", "paused-prompt", "paused-prompt-message",
  "paused-prompt-title", "resume-blocking", "site-host", "update-filters", "userscript-commands",
  "userscripts-count", "userscripts-empty", "userscripts-list", "userscripts-panel", "userscripts-section",
  "userscripts-toggle", "popup-body", "zapper-activate", "zapper-clear", "zapper-count",
  "zapper-enabled-toggle", "zapper-rules", "zapper-rules-panel", "zapper-rules-toggle",
];
const INPUT_IDS = new Set(["enable-toggle", "no-autoplay-enabled-toggle", "no-autoplay-site-toggle", "cosmetic-site-toggle", "userscripts-toggle", "zapper-enabled-toggle"]);
const BUTTON_IDS = new Set(["resume-blocking", "update-filters", "zapper-activate", "zapper-clear", "zapper-rules-toggle", "filter-lists-toggle", "filter-lists-mode", "cosmetic-override-reset", "autoplay-override-reset", "open-site-overrides"]);
const HIDDEN_IDS = new Set(["userscripts-panel", "zapper-rules-panel", "filter-lists-panel", "cosmetic-override-meta", "cosmetic-override-reset", "autoplay-override-meta", "autoplay-override-reset", "site-overrides-footer"]);

async function createPopup({
  os = "mac",
  search = "",
  tabsQuery,
  tabsGet,
  tabSendMessage,
  runtimeSendMessage,
  sendNativeMessage = async () => { throw new Error("Native messaging is unavailable in the popup"); },
} = {}) {
  const timers = createFakeTimers();
  const elements = new Map();
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeFakeElement("div", id));
    return elements.get(id);
  };
  for (const id of POPUP_IDS) {
    const tag = INPUT_IDS.has(id) ? "input" : BUTTON_IDS.has(id) ? "button" : "div";
    const el = makeFakeElement(tag, id);
    if (HIDDEN_IDS.has(id)) el.hidden = true;
    elements.set(id, el);
  }
  const storage = new Map();
  const docListeners = new Map();
  const tabListeners = { activated: [], updated: [] };
  const reloads = [];

  const browser = {
    i18n: { getMessage: () => "" },
    runtime: {
      getPlatformInfo: async () => ({ os }),
      sendMessage: runtimeSendMessage,
      sendNativeMessage,
    },
    tabs: {
      query: tabsQuery,
      get: tabsGet,
      sendMessage: tabSendMessage,
      reload: async (tabId, options) => { reloads.push({ tabId, options }); },
      update: async () => {},
      onActivated: { addListener: (fn) => tabListeners.activated.push(fn) },
      onUpdated: { addListener: (fn) => tabListeners.updated.push(fn) },
    },
    storage: {
      local: {
        get: async (keys) => {
          if (keys === null || keys === undefined) return Object.fromEntries(storage.entries());
          if (typeof keys === "string") return storage.has(keys) ? { [keys]: storage.get(keys) } : {};
          return Object.fromEntries((Array.isArray(keys) ? keys : [keys]).map((k) => [k, storage.get(k)]));
        },
        set: async (vals) => { for (const [k, v] of Object.entries(vals)) storage.set(k, v); },
        remove: async (keys) => { for (const k of Array.isArray(keys) ? keys : [keys]) storage.delete(k); },
      },
    },
  };

  const sandbox = {
    browser, console, URL, URLSearchParams, Promise, Array, Boolean, Error, Map, Number, Object, RegExp, Set, String,
    Date: timers.Date,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    document: {
      hidden: false, activeElement: null,
      body: makeFakeElement("body"),
      documentElement: makeFakeElement("html"),
      scrollingElement: makeFakeElement("html"),
      getElementById: getEl,
      createElement: (tag) => makeFakeElement(tag),
      querySelector: (sel) => (sel === ".popup-body" ? elements.get("popup-body") ?? null : null),
      querySelectorAll: () => [],
      addEventListener(type, fn) {
        if (!docListeners.has(type)) docListeners.set(type, []);
        docListeners.get(type).push(fn);
      },
    },
    CSS: { supports: () => os === "ios" },
    navigator: os === "ios" ? { userAgent: "Mobile Safari", maxTouchPoints: 5 } : { userAgent: "Mac", platform: "MacIntel", maxTouchPoints: 0 },
    innerWidth: os === "ios" ? 390 : 400,
    innerHeight: 640,
    matchMedia: () => ({ matches: os !== "ios", addEventListener() {}, removeEventListener() {} }),
    requestAnimationFrame: (fn) => fn(),
    location: { search, href: search ? `safari-web-extension://test/pages/popup/popup.html${search}` : "" },
    close() {},
    addEventListener() {},
  };
  sandbox.window = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(`${instrumentedPopup}\nglobalThis.__refreshPopupForTest = refreshUi;`, sandbox, { filename: "popup.js" });
  for (const fn of docListeners.get("DOMContentLoaded") || []) fn();
  await sandbox.__popupLoadPromise;

  const advance = async (ms = 260) => {
    await timers.advance(ms);
    await settle();
  };
  const refresh = async () => {
    let done = false;
    const p = sandbox.__refreshPopupForTest().finally(() => { done = true; });
    await settle();
    for (let i = 0; i < 20 && !done; i += 1) await timers.advance(100);
    return p;
  };
  return { sandbox, elements, storage, docListeners, tabListeners, reloads, timers, advance, refresh };
}

{
  const media = rawPopupSource.slice(rawPopupSource.indexOf("const MEDIA_STATE_TEXT"), rawPopupSource.indexOf("function setupListeners()"));
  const elements = {};
  for (const id of ["media-audio", "media-video", "media-youtube-actions", "media-retry"]) {
    elements[id] = makeElement("button", id);
    elements[id].style.removeProperty = () => {};
  }
  const url = "https://www.youtube.com/watch?v=DtVBCG6ThDk";
  const error = "[youtube] DtVBCG6ThDk: Sign in to confirm you’re not a bot.";
  const sent = [];
  let status, retried = false, staleReads = 0, tooLarge = false, huge = false, now = 0;
  const timers = [];
  const createdAt = Date.now() - 1000;
  const cookies = [
    { domain: ".youtube.com", name: "SID", value: "synthetic-secret", path: "/", secure: true, httpOnly: true, expirationDate: 4102444800 },
    { domain: ".example.org", name: "other", value: "must-not-leave", path: "/", secure: false },
    { domain: ".youtube.com", name: "bad", value: "tab\there", path: "/" },
  ];
  const { verify, setup } = vm.runInNewContext(media + "\n({verify: needsYouTubeVerification, setup: setupMediaDownloads})", {
    URL, clearTimeout, setTimeout: fn => { timers.push(fn); return timers.length; },
    document: { getElementById: id => elements[id] },
    t: (key, args, fallback) => fallback,
    browser: { cookies: { getAll: async () => huge ? [{ domain: ".youtube.com", name: "big", value: "x".repeat(600 * 1024), path: "/" }] : cookies }, runtime: { sendNativeMessage: async (_, message) => {
      sent.push(message);
      if (message.command === "retryYouTubeSession") {
        if (tooLarge) return { error: "The request is too large (limit 1 MiB)." };
        retried = true; return { ok: true };
      }
      // The app keeps publishing the old failure for two reads after it accepts the retry.
      const stale = retried && staleReads++ < 2;
      return { jobs: [{ id: "job1", url, kind: "video", state: retried && !stale ? "finished" : "failed",
        error: retried && !stale ? undefined : error, usedYouTubeSession: retried && !stale, createdAt }] };
    } } },
  });
  setup({ url }, text => { status = text; });
  await settle();
  assert.match(status, /YouTube requires verification/);
  assert.match(status, /sends your signed-in YouTube cookies/);
  assert.equal(elements["media-youtube-actions"].hidden, false);
  // Opening the popup never sends the session; only the click does, once.
  assert.equal(sent.some(m => m.command === "retryYouTubeSession"), false);
  const first = elements["media-retry"].onclick();
  const second = elements["media-retry"].onclick();
  await Promise.all([first, second]);
  await settle();
  const sessions = sent.filter(m => m.command === "retryYouTubeSession");
  assert.equal(sessions.length, 1);
  assert.equal(sessions[0].value, "job1");
  assert.match(sessions[0].cookies, /^# Netscape HTTP Cookie File\n#HttpOnly_\.youtube\.com\tTRUE\t\/\tTRUE\t4102444800\tSID\tsynthetic-secret\n$/);
  assert.doesNotMatch(sessions[0].cookies, /must-not-leave|here/);
  // A stale failure after the accepted retry does not end polling; the final state arrives.
  for (let i = 0; i < 6 && timers.length && !elements["media-video"].classList.contains("is-done"); i++) { await timers.shift()(); await settle(); }
  assert.ok(staleReads >= 3);
  assert.equal(elements["media-video"].classList.contains("is-done"), true);
  assert.equal(status, "");
  // Over the 512 KiB session limit nothing is sent; the user sees the localized message.
  huge = true; retried = false;
  const before = sent.length;
  elements["media-retry"].onclick = null;
  await setup({ url }, text => { status = text; });
  await settle();
  await elements["media-retry"].onclick();
  assert.equal(sent.slice(before).some(m => m.command === "retryYouTubeSession"), false);
  assert.match(status, /too large/i);
  // The app's own "too large" reply gets the same message, not the generic one.
  huge = false; tooLarge = true;
  await setup({ url }, text => { status = text; });
  await settle();
  await elements["media-retry"].onclick();
  assert.match(status, /too large/i);
  assert.doesNotMatch(status, /could not start/i);
  assert.equal(verify("https://www.youtube.com/watch?v=DtVBCG6ThDk", error), true);
  assert.equal(verify("https://youtu.be/DtVBCG6ThDk", error.replace("’", "'")), true);
  assert.equal(verify("https://notyoutube.com/watch", error), false);
  assert.equal(verify("https://youtube.com/watch", "Video unavailable"), false);
  assert.equal(verify(url, "unable to download video data: HTTP Error 403: Forbidden"), true);
  assert.equal(verify("https://example.org/", "HTTP Error 403: Forbidden"), false);
}

// ---------------------------------------------------------------------------
// 1. Tab targeting across Safari profiles & Private Browsing windows (#1113)
// ---------------------------------------------------------------------------
{
  const runTargeting = async ({ search = "", tabsById, queryTabs, probeByTabId }) => {
    const nativeMessages = [];
    const ctx = await createPopup({
      os: "ios", search,
      tabsQuery: async (q) => queryTabs(q),
      tabsGet: async (id) => { const t = tabsById.get(id); if (!t) throw new Error(`Tab ${id} not found`); return t; },
      tabSendMessage: async (tabId, msg) => {
        if (msg?.type === "safeguard:pageSupportProbe") {
          const p = probeByTabId.get(tabId);
          if (!p) throw new Error("No content script");
          return p;
        }
        return { ok: true };
      },
      runtimeSendMessage: async (msg) => {
        if (msg?.action === "safeguard:popup:nativeMessage") {
          nativeMessages.push(msg.message);
          if (msg.message.action === "getPopupState") {
            return {
              ok: true, response: {
                ok: true,
                pauseState: { paused: false, filtersPaused: false, userScriptsPaused: false, elementZapperPaused: false, resumeAvailable: false },
                siteState: { disabled: false, whitelisted: false, allDisabled: false },
                siteFilterLists: { ok: true, categories: [], lists: [] },
                zapperState: { ok: true, rules: [], disabled: false },
                noAutoplayState: { enabled: false, siteAllowed: false, globalEnabled: false, overrideState: "none" },
                cosmeticState: { ok: true, enabled: true, globalEnabled: true, overrideState: "none" },
                pageUserScripts: { siteDisabled: false, userScripts: [] },
              },
            };
          }
          if (msg.message.action === "setSiteZapperDisabled") return { ok: true, response: { ok: true, disabled: msg.message.disabled === true } };
          return { ok: true, response: { ok: true } };
        }
        return { ok: true, commands: [] };
      },
    });
    return { ...ctx, nativeMessages };
  };

  const privatePair = new Map([
    [11, { id: 11, windowId: 1, active: true, incognito: true, url: "https://uguu.se/" }],
    [42, { id: 42, windowId: 2, active: true, incognito: false, url: "https://claude.ai/chat/1" }],
  ]);
  const privateProbes = new Map([
    [11, { ok: true, host: "uguu.se", protocol: "https:", visible: false, hasFocus: false }],
    [42, { ok: true, host: "claude.ai", protocol: "https:", visible: true, hasFocus: true }],
  ]);
  const qPrivateFirst = (q) => (q.currentWindow ? [privatePair.get(11)] : [privatePair.get(11), privatePair.get(42)]);

  const bound = await runTargeting({ search: "?tabId=42", tabsById: privatePair, queryTabs: qPrivateFirst, probeByTabId: privateProbes });
  check("?tabId=42 targets claude.ai despite currentWindow returning private uguu.se",
    bound.elements.get("site-host").textContent === "claude.ai" && bound.nativeMessages.every((m) => m.host !== "uguu.se"));

  const selfCorrect = await runTargeting({
    search: "", tabsById: privatePair, queryTabs: qPrivateFirst,
    probeByTabId: new Map([[11, privateProbes.get(11)], [42, { ok: true, host: "claude.ai", protocol: "https:", visible: true, hasFocus: false }]]),
  });
  selfCorrect.elements.get("zapper-enabled-toggle").checked = false;
  selfCorrect.elements.get("zapper-enabled-toggle").dispatchEvent({ type: "change" });
  await selfCorrect.advance();
  check("hidden currentWindow tab self-corrects to visible active tab and routes zapper toggle",
    selfCorrect.elements.get("site-host").textContent === "claude.ai"
      && selfCorrect.nativeMessages.find((m) => m.action === "setSiteZapperDisabled")?.hostname === "claude.ai");

  const sideBySide = new Map([
    [20, { id: 20, windowId: 1, active: true, url: "https://left.example/" }],
    [21, { id: 21, windowId: 2, active: true, url: "https://right.example/" }],
  ]);
  const side = await runTargeting({
    tabsById: sideBySide,
    queryTabs: (q) => (q.currentWindow ? [sideBySide.get(20)] : [sideBySide.get(20), sideBySide.get(21)]),
    probeByTabId: new Map([
      [20, { ok: true, host: "left.example", protocol: "https:", visible: true, hasFocus: false }],
      [21, { ok: true, host: "right.example", protocol: "https:", visible: true, hasFocus: true }],
    ]),
  });
  check("visible currentWindow tab is never overridden by another visible window", side.elements.get("site-host").textContent === "left.example");

  const sameWin = new Map([
    [42, { id: 42, windowId: 2, active: true, url: "https://claude.ai/" }],
    [43, { id: 43, windowId: 2, active: true, url: "https://example.org/" }],
  ]);
  const switched = await runTargeting({
    search: "?tabId=42", tabsById: sameWin, queryTabs: () => [sameWin.get(43)],
    probeByTabId: new Map([
      [42, { ok: true, host: "claude.ai", protocol: "https:", visible: true, hasFocus: true }],
      [43, { ok: true, host: "example.org", protocol: "https:", visible: true, hasFocus: true }],
    ]),
  });
  assert.equal(switched.elements.get("site-host").textContent, "claude.ai");
  for (const fn of switched.tabListeners.activated) fn({ tabId: 43, windowId: 2 });
  await switched.advance();
  check("same-window tabs.onActivated updates boundTabId", switched.elements.get("site-host").textContent === "example.org");

  const fallbackMap = new Map([[50, { id: 50, windowId: 1, active: true, url: "https://fallback.example/" }]]);
  const stale = await runTargeting({
    search: "?tabId=999", tabsById: fallbackMap, queryTabs: () => [fallbackMap.get(50)],
    probeByTabId: new Map([[50, { ok: true, host: "fallback.example", protocol: "https:", visible: true, hasFocus: true }]]),
  });
  check("stale ?tabId= falls back cleanly to tabs.query", stale.elements.get("site-host").textContent === "fallback.example");
}

// ---------------------------------------------------------------------------
// 2. Site state, userscripts, zapper, noAutoplay, cosmetic filtering, batching
// ---------------------------------------------------------------------------
{
  const nativeMessages = [];
  const runtimeMessages = [];
  const siteScripts = [
    { id: "script-enabled", name: "Enabled Script", disabledForSite: false, running: true },
    { id: "script-disabled", name: "Disabled Script", disabledForSite: true, running: false },
  ];
  const defaultFilterLists = {
    ok: true,
    categories: [
      { id: "Ads", name: "Ads", enabledCount: 1, totalCount: 1, enabled: true, overridden: false },
      { id: "Annoyances", name: "Annoyances", enabledCount: 0, totalCount: 1, enabled: false, overridden: true },
    ],
    lists: [
      { id: "list-ads", name: "AdGuard Base", category: "Ads", categoryName: "Ads", enabled: true, overridden: false },
      { id: "list-annoy", name: "Cookie Notices", category: "Annoyances", categoryName: "Annoyances", enabled: false, overridden: true },
    ],
  };

  let componentsDisabled = false, filterDisabled = true, whitelisted = false, paused = false;
  let rejectCombined = false, relayAsleep = false, failAfterCombinedSave = false, combinedApplyWarning = false;
  let zapperMutationResponse = { ok: true, disabled: true };
  let zapperRules = [];
  let noAutoplayGlobalEnabled = true, noAutoplaySiteAllowedOverride = null;
  let cosmeticGlobalEnabled = true, cosmeticSiteEnabled = true;
  let siteStateHook = null, supportBatchedPopupState = false, batchedPopupHook = null;
  let activeTab = { id: 9, url: "https://example.com/page", active: true, windowId: 1 };

  const makeOverrideState = (globalOn, active) => (globalOn ? (active ? "none" : "excluded") : (active ? "included" : "none"));
  const makeBatchResponse = (overrides = {}) => ({
    ok: true,
    pauseState: { paused: false, filtersPaused: false, userScriptsPaused: false, elementZapperPaused: false, resumeAvailable: false },
    siteState: { disabled: false, whitelisted: false, allDisabled: false },
    siteFilterLists: { ok: true, categories: [], lists: [] },
    zapperState: { ok: true, rules: [], disabled: false },
    noAutoplayState: { enabled: true, siteAllowed: false, globalEnabled: true, overrideState: "none" },
    cosmeticState: { ok: true, enabled: true, globalEnabled: true, overrideState: "none" },
    pageUserScripts: { siteDisabled: false, userScripts: siteScripts.map((s) => ({ ...s })) },
    ...overrides,
  });

  const nativeHandler = async (message) => {
    nativeMessages.push(message);
    switch (message?.action) {
      case "getPopupState": {
        if (!supportBatchedPopupState) throw new Error("Invalid popup native request");
        if (batchedPopupHook) return batchedPopupHook(message);
        const siteAllowed = noAutoplaySiteAllowedOverride ?? componentsDisabled;
        return {
          ok: true,
          pauseState: { paused, filtersPaused: paused, userScriptsPaused: paused, elementZapperPaused: paused, resumeAvailable: false },
          siteState: { disabled: filterDisabled, whitelisted, allDisabled: whitelisted || componentsDisabled },
          siteFilterLists: defaultFilterLists,
          zapperState: { ok: true, rules: zapperRules.slice(), disabled: componentsDisabled },
          noAutoplayState: { enabled: !siteAllowed, siteAllowed, globalEnabled: noAutoplayGlobalEnabled, overrideState: makeOverrideState(noAutoplayGlobalEnabled, !siteAllowed) },
          cosmeticState: { ok: true, enabled: cosmeticSiteEnabled, globalEnabled: cosmeticGlobalEnabled, overrideState: makeOverrideState(cosmeticGlobalEnabled, cosmeticSiteEnabled) },
          pageUserScripts: { siteDisabled: componentsDisabled, userScripts: siteScripts.map((s) => ({ ...s })) },
        };
      }
      case "getBlockingPausedState":
        return { paused, filtersPaused: paused, userScriptsPaused: paused, elementZapperPaused: paused, resumeAvailable: false };
      case "getSiteFilterDisabledState":
        return siteStateHook ? siteStateHook(message) : { disabled: filterDisabled, whitelisted, allDisabled: whitelisted || componentsDisabled };
      case "getPageUserScripts":
        return { siteDisabled: componentsDisabled, userScripts: siteScripts.map((s) => ({ ...s })) };
      case "getZapperRules":
        return { ok: true, rules: zapperRules.slice(), disabled: componentsDisabled };
      case "getNoAutoplayState": {
        const siteAllowed = noAutoplaySiteAllowedOverride ?? componentsDisabled;
        return { enabled: !siteAllowed, siteAllowed, globalEnabled: noAutoplayGlobalEnabled };
      }
      case "setNoAutoplayEnabled":
        noAutoplayGlobalEnabled = message.enabled === true;
        return { ok: true, enabled: noAutoplayGlobalEnabled };
      case "setNoAutoplaySiteAllowed":
        noAutoplaySiteAllowedOverride = message.allowed === true;
        return { ok: true, enabled: !noAutoplaySiteAllowedOverride, siteAllowed: noAutoplaySiteAllowedOverride, globalEnabled: noAutoplayGlobalEnabled };
      case "setAllSiteComponentsDisabled":
        if (rejectCombined) return { ok: false, error: "Save failed" };
        componentsDisabled = filterDisabled = message.disabled;
        if (failAfterCombinedSave) throw new Error("Response lost after save");
        return { ok: true, disabled: componentsDisabled, requiresFullApply: combinedApplyWarning };
      case "setSiteFilterDisabledState":
        filterDisabled = message.disabled; componentsDisabled = false;
        return { disabled: filterDisabled };
      case "setUserScriptSiteDisabledState":
        return { ok: true };
      case "setSiteZapperDisabled":
        return zapperMutationResponse;
      case "getSiteFilterLists":
        return defaultFilterLists;
      case "setSiteFilterCategoryState":
      case "setSiteFilterListState":
        return {
          ok: true, changed: true, requiresFullApply: true,
          categories: [
            { id: "Ads", name: "Ads", enabled: true, totalCount: 2, enabledCount: 2, overridden: false },
            { id: "Annoyances", name: "Annoyances", enabled: message.enabled === true, totalCount: 1, enabledCount: message.enabled === true ? 1 : 0, overridden: true },
          ],
          lists: [
            { id: "list-ads", name: "EasyList", category: "Ads", categoryName: "Ads", enabled: true, overridden: false },
            { id: "list-annoy", name: "Cookie Notices", category: "Annoyances", categoryName: "Annoyances", enabled: message.enabled === true, overridden: true },
          ],
        };
      case "getSiteCosmeticFilteringState":
        return { ok: true, enabled: cosmeticSiteEnabled, globalEnabled: cosmeticGlobalEnabled, overrideState: makeOverrideState(cosmeticGlobalEnabled, cosmeticSiteEnabled) };
      case "setSiteCosmeticFilteringState":
        cosmeticSiteEnabled = message.reset ? cosmeticGlobalEnabled : message.enabled === true;
        return {
          ok: true, enabled: cosmeticSiteEnabled, globalEnabled: cosmeticGlobalEnabled,
          overrideState: message.reset ? "none" : makeOverrideState(cosmeticGlobalEnabled, cosmeticSiteEnabled),
          changed: true, failedTargets: 0, requiresFullApply: false,
        };
      default:
        return { ok: true };
    }
  };

  const ctx = await createPopup({
    os: "mac",
    tabsQuery: async () => [activeTab],
    tabsGet: async () => activeTab,
    tabSendMessage: async (_id, msg) => (msg?.type === "safeguard:pageSupportProbe" ? { ok: true, protocol: "https:", host: "example.com" } : { ok: true }),
    runtimeSendMessage: async (message) => {
      runtimeMessages.push(message);
      if (message?.action === "safeguard:popup:nativeMessage") {
        if (relayAsleep) return undefined;
        return { ok: true, response: await nativeHandler(message.message) };
      }
      if (message?.action === "safeguard:filterUpdate:getStatus") return { ok: true, state: "idle" };
      if (message?.action === "safeguard:menu:getCommands") return { ok: true, commands: [] };
      if (message?.action === "safeguard:zapper:getRules") return { ok: true, rules: zapperRules.slice(), disabled: componentsDisabled };
      return { ok: true };
    },
    sendNativeMessage: async (_host, message) => {
      if (!relayAsleep) throw new Error("Native messaging is unavailable in the popup");
      return nativeHandler(message);
    },
  });
  const { sandbox, elements, storage, docListeners, tabListeners, reloads, advance, refresh } = ctx;

  // Initial render & userscript per-site controls
  const rows = elements.get("userscripts-list").children;
  const inputs = rows.map((r) => r.children[1].children[0]);
  check("popup init loads page userscripts, keeps them configurable when site blocking is off, and keeps whole-site switch on",
    nativeMessages.some((m) => m.action === "getPageUserScripts" && m.url === "https://example.com/page")
      && elements.get("userscripts-section").hidden === false && rows.length === 2
      && inputs.every((i) => !i.disabled) && inputs[0].checked && !inputs[1].checked
      && elements.get("userscripts-count").textContent === "1"
      && !elements.get("enable-toggle").checked && elements.get("site-enabled-toggle").checked
      && elements.get("error").textContent === "");

  await refresh();
  const refInputs = elements.get("userscripts-list").children.map((r) => r.children[1].children[0]);
  const refreshedUnlocked = refInputs.every((i) => !i.disabled) && refInputs[0].checked && !refInputs[1].checked;
  refInputs[1].checked = true;
  refInputs[1].dispatchEvent({ type: "change" });
  await advance();
  const toggleReq = nativeMessages.find((m) => m.action === "setUserScriptSiteDisabledState");
  check("userscript site toggle writes native, refreshes UI, and reloads tab",
    refreshedUnlocked && toggleReq?.scriptId === "script-disabled" && toggleReq.host === "example.com" && toggleReq.disabled === false
      && elements.get("userscripts-list").children[1].children[1].children[0].checked === true
      && reloads.some((e) => e.tabId === 9));

  // Zapper relay acknowledgment & asleep fallback
  await vm.runInContext("setSiteZapperDisabled('example.com', true)", sandbox);
  const savedTrue = storage.get("safeguard.zapperMeta.v1:example.com")?.disabled === true;
  zapperMutationResponse = {};
  let rejected = false;
  try { await vm.runInContext("setSiteZapperDisabled('example.com', false)", sandbox); } catch { rejected = true; }
  const keptTrue = storage.get("safeguard.zapperMeta.v1:example.com")?.disabled === true;
  zapperMutationResponse = { ok: true, disabled: false };
  await vm.runInContext("setSiteZapperDisabled('example.com', false)", sandbox);
  check("zapper toggle persists valid acks and rejects malformed ones",
    savedTrue && rejected && keptTrue && storage.get("safeguard.zapperMeta.v1:example.com")?.disabled === false);

  relayAsleep = true;
  storage.set("safeguardConfigCacheV2", { engineTimestamp: 1, entries: [] });
  const asleepState = await vm.runInContext("sendNativeMessage({ action: 'getBlockingPausedState' })", sandbox);
  relayAsleep = false;
  check("asleep relay falls back to direct native and drops persisted config cache",
    asleepState?.paused === false && !storage.has("safeguardConfigCacheV2"));

  // Authoritative zapper counts override stale cache
  storage.set("safeguard.zapperRules.v1:example.com", []); zapperRules = [".ad", ".banner"];
  await refresh();
  const nonEmptyOk = elements.get("zapper-count").textContent === "2" && elements.get("zapper-clear").disabled === false;
  storage.set("safeguard.zapperRules.v1:example.com", [".stale"]); zapperRules = [];
  await refresh();
  check("authoritative zapper counts override stale local cache in both directions",
    nonEmptyOk && elements.get("zapper-count").textContent === "0" && elements.get("zapper-clear").disabled === true);

  // No Autoplay cache fidelity across site overrides
  noAutoplayGlobalEnabled = false; noAutoplaySiteAllowedOverride = false;
  await vm.runInContext("getNoAutoplayState('example.com')", sandbox);
  const na1 = storage.get("safeguard.noAutoplay.enabled.v1") === false && !storage.has("safeguard.noAutoplayAllow.v1:example.com");
  await vm.runInContext("setNoAutoplaySiteAllowed('example.com', false)", sandbox);
  const na2 = storage.get("safeguard.noAutoplay.enabled.v1") === false && !storage.has("safeguard.noAutoplayAllow.v1:example.com");
  noAutoplayGlobalEnabled = true; noAutoplaySiteAllowedOverride = true;
  await vm.runInContext("getNoAutoplayState('example.com')", sandbox);
  const na3 = storage.get("safeguard.noAutoplay.enabled.v1") === true && storage.get("safeguard.noAutoplayAllow.v1:example.com") === true;
  await vm.runInContext("setNoAutoplaySiteAllowed('example.com', true)", sandbox);
  const na4 = storage.get("safeguard.noAutoplay.enabled.v1") === true && storage.get("safeguard.noAutoplayAllow.v1:example.com") === true;
  noAutoplaySiteAllowedOverride = null;
  check("noAutoplay global cache stays intact under per-site block/allow overrides", na1 && na2 && na3 && na4);

  // Whole-site switch, mixed state, failures, lost response, warning, master-whitelist, pause, unsupported
  const changeToggle = async (id, checked) => {
    elements.get(id).checked = checked;
    elements.get(id).dispatchEvent({ type: "change" });
    await advance(500);
  };
  await changeToggle("site-enabled-toggle", false);
  check("whole-site off uses one native mutation and refreshes every component",
    nativeMessages.filter((m) => m.action === "setAllSiteComponentsDisabled").length === 1
      && !elements.get("site-enabled-toggle").checked && !elements.get("enable-toggle").checked
      && !elements.get("userscripts-site-toggle").checked && !elements.get("zapper-enabled-toggle").checked
      && !elements.get("no-autoplay-site-toggle").checked && elements.get("blocking-status").textContent === "Disabled");
  await changeToggle("site-enabled-toggle", true);
  check("whole-site on restores all components with autoplay blocked",
    elements.get("site-enabled-toggle").checked && elements.get("enable-toggle").checked
      && elements.get("userscripts-site-toggle").checked && elements.get("zapper-enabled-toggle").checked
      && elements.get("no-autoplay-site-toggle").checked);
  await changeToggle("enable-toggle", false);
  check("independent content filtering keeps whole-site switch on and Active",
    elements.get("site-enabled-toggle").checked && !elements.get("enable-toggle").checked && elements.get("blocking-status").textContent === "Active");

  rejectCombined = true; await changeToggle("site-enabled-toggle", false); rejectCombined = false;
  check("failed combined save restores switch and shows error", elements.get("site-enabled-toggle").checked && elements.get("error").textContent.length > 0);
  failAfterCombinedSave = true; const rBefore = reloads.length;
  await changeToggle("site-enabled-toggle", false); failAfterCombinedSave = false;
  check("lost response reconciles committed whole-site state and reloads", !elements.get("site-enabled-toggle").checked && reloads.length > rBefore);
  combinedApplyWarning = true; await changeToggle("site-enabled-toggle", true); combinedApplyWarning = false;
  check("whole-site toggle preserves apply warning", elements.get("error").textContent === "Open Safe Guard to finish applying filters.");

  whitelisted = true; await sandbox.__refreshPopupForTest();
  const wlLocked = !elements.get("site-enabled-toggle").checked && elements.get("site-enabled-toggle").disabled;
  whitelisted = false; paused = true; await sandbox.__refreshPopupForTest();
  const pauseLocked = elements.get("site-enabled-toggle").disabled;
  paused = false; activeTab = { id: 9, url: "about:blank", active: true, windowId: 1 };
  await refresh();
  check("whitelisted, paused, and unsupported pages lock whole-site switch", wlLocked && pauseLocked && elements.get("site-enabled-toggle").disabled);

  // Open popup follows its tab, ignores unrelated events, guards slow races, and catches up on visibilitychange
  const showTab = (url, id = 9, windowId = 1) => { activeTab = { id, url, active: true, windowId }; };
  const fireUpdated = (tabId, changeInfo, url) => { for (const fn of tabListeners.updated) fn(tabId, changeInfo, { id: tabId, url, active: true, windowId: 1 }); };
  const fireActivated = (tabId, windowId) => { for (const fn of tabListeners.activated) fn({ tabId, windowId }); };

  showTab("https://example.com/page"); await sandbox.__refreshPopupForTest();
  showTab("https://other.test/a"); fireUpdated(9, { url: "https://other.test/a" }, "https://other.test/a"); await advance();
  check("navigating tab reloads popup for new host",
    elements.get("site-host").textContent === "other.test" && nativeMessages.some((m) => m.action === "getPageUserScripts" && m.url === "https://other.test/a"));

  const loadsBefore = nativeMessages.filter((m) => m.action === "getBlockingPausedState").length;
  fireUpdated(42, { url: "https://elsewhere.test/" }, "https://elsewhere.test/");
  fireActivated(43, 2);
  fireUpdated(9, { title: "Title only" }, "https://other.test/a");
  await advance();
  check("other tabs, windows, and title-only changes leave popup alone",
    nativeMessages.filter((m) => m.action === "getBlockingPausedState").length === loadsBefore);

  showTab("https://switched.test/", 10); fireActivated(10, 1); await advance();
  check("switching tabs in popup's window reloads it", elements.get("site-host").textContent === "switched.test");

  const slowDef = deferred();
  siteStateHook = (m) => (m.host === "slow.test" ? slowDef.promise : { disabled: false, whitelisted: false, allDisabled: false });
  showTab("https://slow.test/", 10); fireUpdated(10, { url: "https://slow.test/" }, "https://slow.test/"); await advance();
  const lockedWhileSlow = elements.get("enable-toggle").disabled && elements.get("zapper-enabled-toggle").disabled;
  showTab("https://fast.test/", 10); fireUpdated(10, { url: "https://fast.test/" }, "https://fast.test/"); await advance();
  slowDef.resolve({ disabled: true, whitelisted: true, allDisabled: true }); await advance();
  siteStateHook = null;
  check("slow load locks controls and cannot overwrite newer host/state",
    lockedWhileSlow && elements.get("site-host").textContent === "fast.test" && elements.get("enable-toggle").checked
      && !elements.get("enable-toggle").disabled && elements.get("blocking-status").textContent === "Active");

  sandbox.document.hidden = true;
  showTab("https://background.test/", 10); fireUpdated(10, { status: "complete" }, "https://background.test/"); await advance();
  const stayedFast = elements.get("site-host").textContent === "fast.test";
  sandbox.document.hidden = false;
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  await advance();
  check("hidden popup skips reload and catches up when shown", stayedFast && elements.get("site-host").textContent === "background.test");

  // Content Filtering disclosure + Cosmetic Filtering overrides & reset + Site Overrides footer
  filterDisabled = false; whitelisted = false; componentsDisabled = false; paused = false;
  cosmeticGlobalEnabled = true; cosmeticSiteEnabled = true;
  elements.get("filter-lists-panel").hidden = true;
  await refresh();
  const collapsedOk = elements.get("filter-lists-panel").hidden === true && elements.get("filter-lists-count").textContent === "1/2";
  elements.get("filter-lists-toggle").dispatchEvent({ type: "click" });
  await advance();
  const expandedOk = elements.get("filter-lists-panel").hidden === false
    && elements.get("filter-lists-toggle").getAttribute("aria-expanded") === "true"
    && elements.get("cosmetic-site-toggle").checked === true && !elements.get("cosmetic-site-toggle").disabled
    && elements.get("cosmetic-override-meta").hidden === true;

  const relBeforeCos = reloads.length;
  const clrBeforeCos = runtimeMessages.filter((m) => m.action === "safeguard:clearCache").length;
  elements.get("cosmetic-site-toggle").checked = false;
  elements.get("cosmetic-site-toggle").dispatchEvent({ type: "change" });
  await advance();
  const cosOffOk = nativeMessages.some((m) => m.action === "setSiteCosmeticFilteringState" && m.enabled === false)
    && runtimeMessages.filter((m) => m.action === "safeguard:clearCache").length > clrBeforeCos
    && reloads.length > relBeforeCos && !elements.get("cosmetic-site-toggle").checked;

  cosmeticGlobalEnabled = false; cosmeticSiteEnabled = false;
  await refresh();
  const globOffOk = !elements.get("cosmetic-site-toggle").checked && !elements.get("cosmetic-site-toggle").disabled
    && elements.get("cosmetic-override-text").textContent === "Off in Settings";
  elements.get("cosmetic-site-toggle").checked = true;
  elements.get("cosmetic-site-toggle").dispatchEvent({ type: "change" });
  await advance();
  const incOk = elements.get("cosmetic-site-toggle").checked
    && elements.get("cosmetic-override-text").textContent === "On for this site only"
    && !elements.get("cosmetic-override-reset").hidden;
  elements.get("cosmetic-override-reset").dispatchEvent({ type: "click" });
  await advance();
  const resetOk = nativeMessages.some((m) => m.action === "setSiteCosmeticFilteringState" && m.reset === true) && !elements.get("cosmetic-site-toggle").checked;

  cosmeticGlobalEnabled = true; cosmeticSiteEnabled = true; filterDisabled = true;
  await refresh();
  check("Content Filtering disclosure, Cosmetic Filtering toggles/reset/locking, and Site Overrides footer",
    collapsedOk && expandedOk && cosOffOk && globOffOk && incOk && resetOk
      && elements.get("cosmetic-site-toggle").disabled === true && elements.get("site-overrides-footer").hidden === false);

  // Render-once & noAutoplay legacy migration fetch counts
  showTab("https://render-once.test/", 9);
  elements.get("userscripts-list").innerHtmlSetCount = 0;
  await refresh();
  check("fallback refreshUi renders userscripts list once", elements.get("userscripts-list").innerHtmlSetCount === 1);

  const countNA = () => nativeMessages.filter((m) => m.action === "getNoAutoplayState").length;
  storage.set("safeguard.noAutoplay.nativeMigrated.v1", true);
  let n0 = countNA(); await vm.runInContext("getNoAutoplayState('example.com')", sandbox);
  const mig1 = countNA() === n0 + 1;
  storage.delete("safeguard.noAutoplay.nativeMigrated.v1");
  for (const k of [...storage.keys()]) if (k.startsWith("safeguard.noAutoplayAllow.v1:")) storage.delete(k);
  storage.set("safeguard.noAutoplay.enabled.v1", false);
  n0 = countNA(); await vm.runInContext("getNoAutoplayState('example.com')", sandbox);
  const mig2 = countNA() === n0 + 1 && storage.get("safeguard.noAutoplay.nativeMigrated.v1") === true;
  storage.delete("safeguard.noAutoplay.nativeMigrated.v1");
  storage.set("safeguard.noAutoplayAllow.v1:legacy.test", true);
  n0 = countNA(); const w0 = nativeMessages.filter((m) => m.action === "setNoAutoplaySiteAllowed" && m.host === "legacy.test").length;
  await vm.runInContext("getNoAutoplayState('example.com')", sandbox);
  const mig3 = countNA() === n0 + 2 && nativeMessages.filter((m) => m.action === "setNoAutoplaySiteAllowed" && m.host === "legacy.test").length === w0 + 1;
  storage.delete("safeguard.noAutoplayAllow.v1:legacy.test");
  check("getNoAutoplayState skips redundant fetches unless legacy migration writes", mig1 && mig2 && mig3);

  // Batched getPopupState path, stale batch guard, error surfacing, quota resilience, scroll preservation, pause modes (#1227)
  supportBatchedPopupState = true; filterDisabled = false; whitelisted = false; componentsDisabled = false; paused = false;
  cosmeticGlobalEnabled = true; cosmeticSiteEnabled = false; noAutoplayGlobalEnabled = true; noAutoplaySiteAllowedOverride = true;
  zapperRules = [".ad-slot"];
  storage.set("safeguard.noAutoplay.nativeMigrated.v1", true);
  storage.delete("safeguard.zapperRules.v1:batched.test"); storage.delete("safeguard.zapperMeta.v1:batched.test");
  showTab("https://batched.test/article", 12);
  const msgStart = nativeMessages.length, rtStart = runtimeMessages.length;
  elements.get("userscripts-list").innerHtmlSetCount = 0;
  await refresh();
  const batchNative = nativeMessages.slice(msgStart);
  const indiv = new Set(["getBlockingPausedState", "getSiteFilterDisabledState", "getSiteFilterLists", "getZapperRules", "getNoAutoplayState", "getSiteCosmeticFilteringState", "getPageUserScripts"]);
  check("batched getPopupState loads all controls in one native call and renders userscripts once",
    batchNative.filter((m) => m.action === "getPopupState" && m.host === "batched.test" && m.url === "https://batched.test/article").length === 1
      && batchNative.every((m) => !indiv.has(m.action))
      && !runtimeMessages.slice(rtStart).some((m) => m.action === "safeguard:zapper:getRules")
      && elements.get("userscripts-list").innerHtmlSetCount === 1
      && elements.get("site-host").textContent === "batched.test" && elements.get("blocking-status").textContent === "Active"
      && elements.get("enable-toggle").checked && elements.get("site-enabled-toggle").checked
      && elements.get("filter-lists-count").textContent === "1/2" && !elements.get("cosmetic-site-toggle").checked
      && elements.get("cosmetic-override-text").textContent === "Off on this site" && !elements.get("no-autoplay-site-toggle").checked
      && elements.get("zapper-count").textContent === "1" && elements.get("userscripts-count").textContent === "1"
      && !elements.get("site-overrides-footer").hidden);

  const staleBatchDef = deferred();
  batchedPopupHook = (m) => (m.host === "slow-batch.test" ? staleBatchDef.promise : makeBatchResponse());
  showTab("https://slow-batch.test/", 12); fireUpdated(12, { url: "https://slow-batch.test/" }, "https://slow-batch.test/"); await advance();
  showTab("https://fast-batch.test/", 12); fireUpdated(12, { url: "https://fast-batch.test/" }, "https://fast-batch.test/"); await advance();
  staleBatchDef.resolve(makeBatchResponse({ pauseState: { paused: true, filtersPaused: true, userScriptsPaused: true, elementZapperPaused: true, resumeAvailable: false }, siteState: { disabled: true, whitelisted: true, allDisabled: true } }));
  await advance();
  check("stale batched load cannot overwrite newer host or controls",
    elements.get("site-host").textContent === "fast-batch.test" && elements.get("enable-toggle").checked && elements.get("blocking-status").textContent === "Active");

  for (const errMsg of ['Invalid popup sender {"tab":false}', "Native message relay failed"]) {
    const start = nativeMessages.length;
    batchedPopupHook = () => { throw new Error(errMsg); };
    await refresh();
    const actions = nativeMessages.slice(start).map((m) => m.action);
    check(`error "${errMsg}" surfaces without fallback calls`,
      actions.length === 1 && actions[0] === "getPopupState" && elements.get("error").textContent.includes(errMsg));
  }

  batchedPopupHook = null;
  const origSet = sandbox.browser.storage.local.set;
  sandbox.browser.storage.local.set = async () => { throw new Error("QuotaExceededError"); };
  await refresh();
  sandbox.browser.storage.local.set = origSet;
  check("storage failure during batched zapper reconciliation does not abort load",
    elements.get("blocking-status").textContent === "Active" && elements.get("error").textContent === "");

  // Scroll preservation inside Content Filtering toggle
  const popupBody = elements.get("popup-body");
  const scroller = sandbox.document.scrollingElement;
  const filterListEl = elements.get("filter-lists-list");
  await refresh();
  const initialFirst = filterListEl.children[0];
  const toggleInput = filterListEl.children[1]?.children?.[1]?.children?.[0];
  popupBody.scrollTop = 180; scroller.scrollTop = 180;
  toggleInput.checked = true; toggleInput.dispatchEvent({ type: "change" });
  await advance();
  check("toggling inside Content Filtering preserves scroll position",
    popupBody.scrollTop === 180 && scroller.scrollTop === 180 && filterListEl.children[0] === initialFirst && !elements.get("error").hidden);

  // Full pause vs filters-only pause (#1227)
  batchedPopupHook = () => makeBatchResponse({
    pauseState: { paused: true, filtersPaused: true, userScriptsPaused: true, elementZapperPaused: true, resumeAvailable: true },
    noAutoplayState: { enabled: false, siteAllowed: true, globalEnabled: true, overrideState: "none" },
  });
  await refresh();
  const fullPauseOk = elements.get("no-autoplay-site-toggle").disabled && elements.get("cosmetic-site-toggle").disabled;
  batchedPopupHook = () => makeBatchResponse({
    pauseState: { paused: true, filtersPaused: true, userScriptsPaused: false, elementZapperPaused: false, resumeAvailable: true },
  });
  await refresh();
  check("full pause locks autoplay+cosmetic; filters-only pause keeps autoplay usable (#1227)",
    fullPauseOk && !elements.get("no-autoplay-site-toggle").disabled && elements.get("cosmetic-site-toggle").disabled);

  const tabs = [];
  const base = "safari-web-extension://test/pages/settings/index.html";
  sandbox.browser.runtime.getURL = path => "safari-web-extension://test/" + path;
  sandbox.browser.tabs.query = async () => tabs;
  sandbox.browser.tabs.create = async props => tabs.push({ id: 8, ...props });
  sandbox.browser.tabs.update = async (id, props) => Object.assign(tabs.find(tab => tab.id === id), props);
  await sandbox.openAppFromHeader();
  check("header opens filters in a Safari tab", tabs.length === 1 && tabs[0].url.startsWith(base + "#filters"));
  await sandbox.openAppWindow("downloads");
  check("downloads reuse the same tab", tabs.length === 1 && tabs[0].url.startsWith(base + "#downloads"));
  await sandbox.openSiteOverridesFromFooter("example.org");
  check("site settings keep the host in the extension fragment",
    tabs.length === 1 && tabs[0].url === base + "#websites?value=example.org");
}

suite.finish();
