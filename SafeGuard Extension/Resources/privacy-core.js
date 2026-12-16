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

export const DEFAULT_PRIVACY = Object.freeze({
    webrtc: false,       // keep the IP address out of WebRTC (calls go through relays only)
    fingerprint: false,  // noise in canvas, audio and WebGL readouts
    referer: false,      // no Referer on requests to other sites
    exceptions: [],      // sites where the page protections are off
    userAgents: {},      // site -> key of USER_AGENTS
});

export function normalizeHost(host) {
    if (typeof host !== 'string') return '';
    const clean = host.trim().toLowerCase().replace(/^\*\./, '').replace(/\.$/, '');
    if (!/^[a-z0-9.-]+$/.test(clean) || !clean.includes('.')) return '';
    return clean.startsWith('www.') ? clean.slice(4) : clean;
}

function sanitize(raw) {
    const value = raw && typeof raw === 'object' ? raw : {};
    const exceptions = [...new Set((Array.isArray(value.exceptions) ? value.exceptions : [])
        .map(normalizeHost).filter(Boolean))].sort();
    const userAgents = {};
    if (value.userAgents && typeof value.userAgents === 'object') {
        for (const [host, key] of Object.entries(value.userAgents)) {
            const site = normalizeHost(host);
            if (site && USER_AGENTS[key]) userAgents[site] = key;
        }
    }
    return {
        webrtc: value.webrtc === true,
        fingerprint: value.fingerprint === true,
        referer: value.referer === true,
        exceptions,
        userAgents,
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
    if (settings.referer) {
        // Only requests to other sites: a site still sees where on itself a visitor came from.
        rules.push({
            id: REFERER_RULE_ID,
            priority: 2,
            action: { type: 'modifyHeaders', requestHeaders: [{ header: 'Referer', operation: 'remove' }] },
            condition: {
                domainType: 'thirdParty',
                excludedInitiatorDomains: settings.exceptions.length ? settings.exceptions : undefined,
                resourceTypes: ALL_RESOURCE_TYPES.filter(type => type !== 'main_frame'),
            },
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
        if (rule.condition.excludedInitiatorDomains === undefined) delete rule.condition.excludedInitiatorDomains;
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
