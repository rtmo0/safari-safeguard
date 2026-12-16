// Safe Guard privacy: puts the page scripts and header rules back in place
// whenever the background starts, after an update or a Safari restart, and
// deletes the cookies of closed sites when that is on.
import { applyPrivacy, loadPrivacy, sweepCookies, PRIVACY_STORAGE_KEY } from "./privacy-core.js";

const api = globalThis.browser || globalThis.chrome;
const syncPrivacy = () => loadPrivacy().then(applyPrivacy).catch(() => {});

let sweepTimer = null;
// A tab closing may be one of several of a site, or a reload in a new tab:
// look a few seconds later.
const scheduleSweep = (delay = 5000) => {
  clearTimeout(sweepTimer);
  sweepTimer = setTimeout(() => { sweepCookies().catch(() => {}); }, delay);
};

if (api.runtime.onStartup) api.runtime.onStartup.addListener(() => { syncPrivacy(); scheduleSweep(1000); });
if (api.runtime.onInstalled) api.runtime.onInstalled.addListener(syncPrivacy);
if (api.tabs && api.tabs.onRemoved) api.tabs.onRemoved.addListener(() => scheduleSweep());
if (api.tabs && api.tabs.onUpdated) {
  api.tabs.onUpdated.addListener((tabId, change) => { if (change && change.url) scheduleSweep(15000); });
}
if (api.storage && api.storage.onChanged) {
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes[PRIVACY_STORAGE_KEY]) scheduleSweep(2000);
  });
}
syncPrivacy();
