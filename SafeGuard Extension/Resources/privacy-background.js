// Safe Guard privacy: puts the page scripts and header rules back in place
// whenever the background starts, after an update or a Safari restart.
import { applyPrivacy, loadPrivacy } from "./privacy-core.js";

const syncPrivacy = () => loadPrivacy().then(applyPrivacy).catch(() => {});
const api = globalThis.browser || globalThis.chrome;
if (api.runtime.onStartup) api.runtime.onStartup.addListener(syncPrivacy);
if (api.runtime.onInstalled) api.runtime.onInstalled.addListener(syncPrivacy);
syncPrivacy();
