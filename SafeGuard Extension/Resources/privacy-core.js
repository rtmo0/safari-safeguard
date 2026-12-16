// Safe Guard privacy: settings and their install as page scripts and header rules.
// Shared by the background (installs them at startup) and the popup (changes them).
//
// Everything lives in the extension: the settings in storage.local, the page
// scripts registered in the page world, the headers as dynamic DNR rules.

const browserAPI = globalThis.browser || globalThis.chrome;

export const PRIVACY_STORAGE_KEY = 'safeguard.privacy.v1';

// Rules 1710000–1710999 belong to privacy; the blocked-request count, GPC and
// removeparam use other ranges.
const RULE_BASE = 1710000;
const RULE_LIMIT = 1711000;
const REFERER_RULE_ID = RULE_BASE;
const HTTPS_RULE_ID = RULE_BASE + 1;
const LANGUAGE_RULE_ID = RULE_BASE + 2;
const UA_RULE_FIRST = RULE_BASE + 100;
const SCRIPT_PREFIX = 'safeguard-privacy-';

const CHALLENGE_EXCLUDES = [
    '*://challenges.cloudflare.com/*',
    '*://*.challenges.cloudflare.com/*',
    '*://*/cdn-cgi/challenge*',
];

const ALL_RESOURCE_TYPES = ['main_frame', 'sub_frame', 'stylesheet', 'script', 'image', 'font',
    'xmlhttprequest', 'ping', 'media', 'websocket', 'other'];

// Browsers a site can be shown instead of Safari, for sites that refuse Safari.
// Versions are frozen at a recent release; the page script repeats them.
export const USER_AGENTS = {
    'chrome-mac': {
        name: 'Chrome (Mac)',
        ua: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36',
    },
    'chrome-win': {
        name: 'Chrome (Windows)',
        ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36',
    },
    'edge-win': {
        name: 'Edge (Windows)',
        ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0',
    },
    'firefox-win': {
        name: 'Firefox (Windows)',
        ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:146.0) Gecko/20100101 Firefox/146.0',
    },
    'safari-iphone': {
        name: 'Safari (iPhone)',
        ua: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1',
    },
};

// Countries a profile can pass for: time zone, languages and a city for
// geolocation. Pick the one your proxy or VPN exits in, so the page sees one
// consistent person. identity-<id>.js carries the same values to the page.
export const IDENTITIES = {
    'us-east': { name: 'США — Нью‑Йорк', tz: 'America/New_York', langs: ['en-US', 'en'], lat: 40.7128, lon: -74.006 },
    'us-west': { name: 'США — Лос‑Анджелес', tz: 'America/Los_Angeles', langs: ['en-US', 'en'], lat: 34.0522, lon: -118.2437 },
    'ca': { name: 'Канада — Торонто', tz: 'America/Toronto', langs: ['en-CA', 'en'], lat: 43.6532, lon: -79.3832 },
    'uk': { name: 'Великобритания — Лондон', tz: 'Europe/London', langs: ['en-GB', 'en'], lat: 51.5074, lon: -0.1278 },
    'de': { name: 'Германия — Берлин', tz: 'Europe/Berlin', langs: ['de-DE', 'de', 'en'], lat: 52.52, lon: 13.405 },
    'nl': { name: 'Нидерланды — Амстердам', tz: 'Europe/Amsterdam', langs: ['nl-NL', 'nl', 'en'], lat: 52.3676, lon: 4.9041 },
    'fr': { name: 'Франция — Париж', tz: 'Europe/Paris', langs: ['fr-FR', 'fr', 'en'], lat: 48.8566, lon: 2.3522 },
    'ch': { name: 'Швейцария — Цюрих', tz: 'Europe/Zurich', langs: ['de-CH', 'de', 'en'], lat: 47.3769, lon: 8.5417 },
    'se': { name: 'Швеция — Стокгольм', tz: 'Europe/Stockholm', langs: ['sv-SE', 'sv', 'en'], lat: 59.3293, lon: 18.0686 },
    'fi': { name: 'Финляндия — Хельсинки', tz: 'Europe/Helsinki', langs: ['fi-FI', 'fi', 'en'], lat: 60.1699, lon: 24.9384 },
    'pl': { name: 'Польша — Варшава', tz: 'Europe/Warsaw', langs: ['pl-PL', 'pl', 'en'], lat: 52.2297, lon: 21.0122 },
    'es': { name: 'Испания — Мадрид', tz: 'Europe/Madrid', langs: ['es-ES', 'es', 'en'], lat: 40.4168, lon: -3.7038 },
    'it': { name: 'Италия — Рим', tz: 'Europe/Rome', langs: ['it-IT', 'it', 'en'], lat: 41.9028, lon: 12.4964 },
    'rs': { name: 'Сербия — Белград', tz: 'Europe/Belgrade', langs: ['sr-RS', 'sr', 'en'], lat: 44.7866, lon: 20.4489 },
    'tr': { name: 'Турция — Стамбул', tz: 'Europe/Istanbul', langs: ['tr-TR', 'tr', 'en'], lat: 41.0082, lon: 28.9784 },
    'ge': { name: 'Грузия — Тбилиси', tz: 'Asia/Tbilisi', langs: ['ka-GE', 'ka', 'en'], lat: 41.7151, lon: 44.8271 },
    'am': { name: 'Армения — Ереван', tz: 'Asia/Yerevan', langs: ['hy-AM', 'hy', 'ru'], lat: 40.1792, lon: 44.4991 },
    'kz': { name: 'Казахстан — Алматы', tz: 'Asia/Almaty', langs: ['ru-KZ', 'ru', 'kk'], lat: 43.2389, lon: 76.8897 },
    'ru': { name: 'Россия — Москва', tz: 'Europe/Moscow', langs: ['ru-RU', 'ru', 'en'], lat: 55.7558, lon: 37.6173 },
    'ae': { name: 'ОАЭ — Дубай', tz: 'Asia/Dubai', langs: ['en-AE', 'en', 'ar'], lat: 25.2048, lon: 55.2708 },
    'sg': { name: 'Сингапур', tz: 'Asia/Singapore', langs: ['en-SG', 'en'], lat: 1.3521, lon: 103.8198 },
    'jp': { name: 'Япония — Токио', tz: 'Asia/Tokyo', langs: ['ja-JP', 'ja', 'en'], lat: 35.6762, lon: 139.6503 },
};

// What a profile switches on everywhere. Per-site choices (exceptions,
// browsers, kept logins) stay the same in every profile.
const GLOBAL_KEYS = ['webrtc', 'fingerprint', 'referer', 'httpsOnly', 'warnings', 'cookies', 'notifications', 'identity'];

export const PROFILES = {
    normal: { webrtc: false, fingerprint: false, referer: false, httpsOnly: false, warnings: true, cookies: false, notifications: false, identity: '' },
    private: { webrtc: true, fingerprint: true, referer: true, httpsOnly: true, warnings: true, cookies: false, notifications: true, identity: '' },
    max: { webrtc: true, fingerprint: true, referer: true, httpsOnly: true, warnings: true, cookies: true, notifications: true, identity: null },
};

export const DEFAULT_PRIVACY = Object.freeze({
    profile: 'normal',   // normal, private, max or custom
    custom: null,        // the switches as last set by hand
    webrtc: false,       // keep the IP address out of WebRTC (calls go through relays only)
    fingerprint: false,  // noise in canvas, audio, WebGL and text metrics
    referer: false,      // no Referer on requests to other sites
    httpsOnly: false,    // open sites over HTTPS
    warnings: true,      // warn about look-alike addresses and passwords without encryption
    cookies: false,      // delete the cookies of sites with no tab open
    notifications: false,// sites cannot ask to send notifications
    identity: '',        // key of IDENTITIES: time zone, language, location
    exceptions: [],      // sites where the protections are off
    userAgents: {},      // site -> key of USER_AGENTS
    keepCookies: [],     // sites whose cookies stay (logins)
});

/// The settings with a profile's switches; "max" keeps the chosen country.
export function withProfile(settings, profile) {
    const next = { ...settings, profile };
    const preset = profile === 'custom' ? settings.custom : PROFILES[profile];
    if (preset) {
        for (const key of GLOBAL_KEYS) {
            if (preset[key] !== null && preset[key] !== undefined) next[key] = preset[key];
        }
    }
    return next;
}

/// A switch changed by hand: the profile becomes "custom" and remembers it.
export function withSwitch(settings, key, value) {
    const next = { ...settings, [key]: value, profile: 'custom' };
    next.custom = Object.fromEntries(GLOBAL_KEYS.map(name => [name, next[name]]));
    return next;
}

export function normalizeHost(host) {
    if (typeof host !== 'string') return '';
    const clean = host.trim().toLowerCase().replace(/^\*\./, '').replace(/\.$/, '');
    if (!/^[a-z0-9.-]+$/.test(clean) || !clean.includes('.')) return '';
    return clean.startsWith('www.') ? clean.slice(4) : clean;
}

const siteList = (list) => [...new Set((Array.isArray(list) ? list : []).map(normalizeHost).filter(Boolean))].sort();

function sanitize(raw) {
    const value = raw && typeof raw === 'object' ? raw : {};
    const exceptions = siteList(value.exceptions);
    const userAgents = {};
    if (value.userAgents && typeof value.userAgents === 'object') {
        for (const [host, key] of Object.entries(value.userAgents)) {
            const site = normalizeHost(host);
            if (site && USER_AGENTS[key]) userAgents[site] = key;
        }
    }
    const custom = value.custom && typeof value.custom === 'object'
        ? Object.fromEntries(GLOBAL_KEYS.map(key => [key, value.custom[key]]))
        : null;
    return {
        profile: ['normal', 'private', 'max', 'custom'].includes(value.profile) ? value.profile : 'normal',
        custom,
        webrtc: value.webrtc === true,
        fingerprint: value.fingerprint === true,
        referer: value.referer === true,
        httpsOnly: value.httpsOnly === true,
        warnings: value.warnings !== false,
        cookies: value.cookies === true,
        notifications: value.notifications === true,
        identity: IDENTITIES[value.identity] ? value.identity : '',
        exceptions,
        userAgents,
        keepCookies: siteList(value.keepCookies),
    };
}

export async function loadPrivacy() {
    const stored = await browserAPI.storage.local.get(PRIVACY_STORAGE_KEY).catch(() => ({}));
    return sanitize(stored && stored[PRIVACY_STORAGE_KEY]);
}

export async function savePrivacy(settings) {
    const clean = sanitize(settings);
    await browserAPI.storage.local.set({ [PRIVACY_STORAGE_KEY]: clean });
    await applyPrivacy(clean);
    return clean;
}

/// The site this host belongs to in the settings: itself or a listed parent.
export function matchingSite(host, sites) {
    let current = normalizeHost(host);
    while (current && current.includes('.')) {
        if (sites.includes(current)) return current;
        current = current.slice(current.indexOf('.') + 1);
    }
    return '';
}

function sitePatterns(sites) {
    return sites.flatMap(site => [`*://${site}/*`, `*://*.${site}/*`]);
}

function sameList(a, b) {
    const left = Array.isArray(a) ? [...a].sort() : [];
    const right = Array.isArray(b) ? [...b].sort() : [];
    return left.length === right.length && left.every((value, index) => value === right[index]);
}

function scriptSpecs(settings) {
    const specs = [];
    const excluded = CHALLENGE_EXCLUDES.concat(sitePatterns(settings.exceptions));
    if (settings.webrtc) {
        specs.push({ id: `${SCRIPT_PREFIX}webrtc`, js: ['privacy-webrtc.js'], matches: ['<all_urls>'],
            excludeMatches: excluded, allFrames: true, runAt: 'document_start', world: 'MAIN' });
    }
    if (settings.fingerprint) {
        specs.push({ id: `${SCRIPT_PREFIX}fingerprint`, js: ['privacy-fingerprint.js'], matches: ['<all_urls>'],
            excludeMatches: excluded, allFrames: true, runAt: 'document_start', world: 'MAIN' });
    }
    if (settings.notifications) {
        specs.push({ id: `${SCRIPT_PREFIX}notifications`, js: ['privacy-notifications.js'], matches: ['<all_urls>'],
            excludeMatches: excluded, allFrames: true, runAt: 'document_start', world: 'MAIN' });
    }
    if (settings.identity) {
        // The country's values first, then the script that applies them.
        specs.push({ id: `${SCRIPT_PREFIX}identity-${settings.identity}`, js: [`identity-${settings.identity}.js`, 'privacy-identity.js'],
            matches: ['<all_urls>'], excludeMatches: excluded, allFrames: true, runAt: 'document_start', world: 'MAIN' });
    }
    // One script per browser, on the sites shown that browser.
    const byAgent = {};
    for (const [site, key] of Object.entries(settings.userAgents)) {
        (byAgent[key] = byAgent[key] || []).push(site);
    }
    for (const [key, sites] of Object.entries(byAgent).sort()) {
        specs.push({ id: `${SCRIPT_PREFIX}ua-${key}`, js: [`ua-${key}.js`], matches: sitePatterns(sites.sort()),
            excludeMatches: CHALLENGE_EXCLUDES, allFrames: true, runAt: 'document_start', world: 'MAIN' });
    }
    return specs;
}

function ruleSpecs(settings) {
    const rules = [];
    const excepted = settings.exceptions.length ? settings.exceptions : undefined;
    if (settings.referer) {
        // Only requests to other sites, links followed included: a site still
        // sees where on itself a visitor came from.
        rules.push({
            id: REFERER_RULE_ID,
            priority: 2,
            action: { type: 'modifyHeaders', requestHeaders: [{ header: 'Referer', operation: 'remove' }] },
            condition: { domainType: 'thirdParty', excludedInitiatorDomains: excepted, resourceTypes: ALL_RESOURCE_TYPES },
        });
    }
    if (settings.httpsOnly) {
        // Named sites only: addresses by IP and local names stay as typed.
        rules.push({
            id: HTTPS_RULE_ID,
            priority: 2,
            action: { type: 'upgradeScheme' },
            condition: {
                regexFilter: '^http://([a-z0-9-]+\\.)+[a-z][a-z0-9-]+(:[0-9]+)?(/|$)',
                excludedRequestDomains: ['localhost', 'local', 'lan', 'home.arpa', 'internal', 'test', 'neverssl.com']
                    .concat(settings.exceptions),
                resourceTypes: ['main_frame', 'sub_frame'],
            },
        });
    }
    if (settings.identity) {
        const langs = IDENTITIES[settings.identity].langs;
        const value = langs.map((lang, index) => index === 0 ? lang : `${lang};q=${(1 - index / 10).toFixed(1)}`).join(',');
        rules.push({
            id: LANGUAGE_RULE_ID,
            priority: 2,
            action: { type: 'modifyHeaders', requestHeaders: [{ header: 'Accept-Language', operation: 'set', value }] },
            condition: { excludedRequestDomains: excepted, excludedInitiatorDomains: excepted, resourceTypes: ALL_RESOURCE_TYPES },
        });
    }
    let id = UA_RULE_FIRST;
    for (const [site, key] of Object.entries(settings.userAgents).sort()) {
        const header = [{ header: 'User-Agent', operation: 'set', value: USER_AGENTS[key].ua }];
        // The site's own pages, and what its pages load from elsewhere.
        rules.push({ id: id++, priority: 3, action: { type: 'modifyHeaders', requestHeaders: header },
            condition: { requestDomains: [site], resourceTypes: ALL_RESOURCE_TYPES } });
        rules.push({ id: id++, priority: 3, action: { type: 'modifyHeaders', requestHeaders: header },
            condition: { initiatorDomains: [site], resourceTypes: ALL_RESOURCE_TYPES } });
    }
    for (const rule of rules) {
        for (const key of Object.keys(rule.condition)) {
            if (rule.condition[key] === undefined) delete rule.condition[key];
        }
    }
    return rules;
}

let applyQueue = Promise.resolve();

/// Makes the registered page scripts and header rules match the settings.
export function applyPrivacy(settings) {
    applyQueue = applyQueue.then(() => applyNow(sanitize(settings))).catch(error => {
        console.warn('[SafeGuard] Privacy setup failed:', error);
    });
    return applyQueue;
}

async function applyNow(settings) {
    const scripting = browserAPI.scripting;
    if (scripting && typeof scripting.registerContentScripts === 'function') {
        const wanted = scriptSpecs(settings);
        const installed = (await scripting.getRegisteredContentScripts().catch(() => []) || [])
            .filter(script => script && typeof script.id === 'string' && script.id.startsWith(SCRIPT_PREFIX));
        const stale = installed.filter(script => {
            const spec = wanted.find(candidate => candidate.id === script.id);
            return !spec || !sameList(spec.matches, script.matches) || !sameList(spec.excludeMatches, script.excludeMatches);
        });
        if (stale.length) {
            await scripting.unregisterContentScripts({ ids: stale.map(script => script.id) });
        }
        const keep = new Set(installed.filter(script => !stale.includes(script)).map(script => script.id));
        const add = wanted.filter(spec => !keep.has(spec.id));
        if (add.length) {
            await scripting.registerContentScripts(add.map(spec => ({ ...spec, persistAcrossSessions: true })))
                .catch(() => scripting.registerContentScripts(add));
        }
    }
    const dnr = browserAPI.declarativeNetRequest;
    if (dnr && typeof dnr.updateDynamicRules === 'function') {
        const current = (await dnr.getDynamicRules().catch(() => []) || [])
            .filter(rule => rule && rule.id >= RULE_BASE && rule.id < RULE_LIMIT);
        const wanted = ruleSpecs(settings);
        const same = current.length === wanted.length
            && wanted.every(rule => JSON.stringify(current.find(item => item.id === rule.id)?.action) === JSON.stringify(rule.action)
                && JSON.stringify(normalizeCondition(current.find(item => item.id === rule.id)?.condition)) === JSON.stringify(normalizeCondition(rule.condition)));
        if (!same) {
            await dnr.updateDynamicRules({ removeRuleIds: current.map(rule => rule.id), addRules: wanted });
        }
    }
}

function normalizeCondition(condition) {
    if (!condition) return null;
    const sorted = {};
    for (const key of Object.keys(condition).sort()) {
        const value = condition[key];
        sorted[key] = Array.isArray(value) ? [...value].sort() : value;
    }
    return sorted;
}

/// The site a cookie or a page belongs to: its registrable domain, roughly.
export function siteOf(host) {
    const clean = normalizeHost(String(host || '').replace(/^\./, ''));
    if (!clean) return '';
    const labels = clean.split('.');
    const lastTwo = labels.slice(-2).join('.');
    const twoLevel = /^(co|com|org|net|gov|ac|edu)\.[a-z]{2}$/.test(lastTwo) || ['msk.ru', 'spb.ru'].includes(lastTwo);
    return labels.slice(twoLevel ? -3 : -2).join('.');
}

/// Deletes the cookies of every site with no tab open, except kept ones.
export async function sweepCookies() {
    const settings = await loadPrivacy();
    if (!settings.cookies || !browserAPI.cookies || typeof browserAPI.cookies.getAll !== 'function') return 0;
    const tabs = await browserAPI.tabs.query({}).catch(() => []);
    const open = new Set();
    for (const tab of tabs || []) {
        try {
            const url = new URL(tab.url || '');
            if (url.protocol === 'http:' || url.protocol === 'https:') open.add(siteOf(url.hostname));
        } catch (_) { /* Not a web page. */ }
    }
    const kept = settings.keepCookies.concat(settings.exceptions);
    let removed = 0;
    for (const cookie of await browserAPI.cookies.getAll({}).catch(() => []) || []) {
        const domain = String(cookie.domain || '').replace(/^\./, '');
        const site = siteOf(domain);
        if (!site || open.has(site) || matchingSite(domain, kept)) continue;
        const url = `${cookie.secure ? 'https' : 'http'}://${domain}${cookie.path || '/'}`;
        const details = { url, name: cookie.name };
        if (cookie.storeId) details.storeId = cookie.storeId;
        if (await browserAPI.cookies.remove(details).catch(() => null)) removed += 1;
    }
    return removed;
}
