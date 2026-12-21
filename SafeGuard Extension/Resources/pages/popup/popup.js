import { loadPrivacy, savePrivacy, matchingSite, normalizeHost, withProfile, withSwitch, IDENTITIES, USER_AGENTS } from '../../privacy-core.js';

const ZAPPER_STORAGE_PREFIX = 'safeguard.zapperRules.v1:';
const ZAPPER_META_PREFIX = 'safeguard.zapperMeta.v1:';
const NO_AUTOPLAY_ENABLED_KEY = 'safeguard.noAutoplay.enabled.v1';
const NO_AUTOPLAY_ALLOW_PREFIX = 'safeguard.noAutoplayAllow.v1:';
const NO_AUTOPLAY_NATIVE_MIGRATED_KEY = 'safeguard.noAutoplay.nativeMigrated.v1';
const SUPPORT_PROBE_TIMEOUT_MS = 1200;
const SUPPORT_PROBE_ATTEMPTS = 5;
const SUPPORT_PROBE_RETRY_DELAY_MS = 200;
const TOP_FRAME_ID = 0;
const NATIVE_MESSAGE_TIMEOUT_MS = 3500;
// Cold native starts on older iPads can take well past the per-message cutoff.
const POPUP_LOAD_TIMEOUT_MS = 15000;
const FILTER_UPDATE_POLL_INTERVAL_MS = 500;
const FILTER_UPDATE_POLL_ATTEMPTS = 120;
let resumeInFlight = false;

function installPopupAppearanceTracking() {
    const root = document.documentElement;
    const preference = window.matchMedia('(prefers-color-scheme: dark)');
    const sync = () => {
        const scheme = preference.matches ? 'dark' : 'light';
        root.dataset.colorScheme = scheme;
        root.style.colorScheme = scheme;
    };
    const resume = () => {
        sync();
        // Safari can restore its appearance after the initial lifecycle event.
        window.requestAnimationFrame(sync);
    };
    preference.addEventListener('change', sync);
    window.addEventListener('pageshow', resume);
    window.addEventListener('focus', resume);
    document.addEventListener('visibilitychange', () => {
        if (!document.hidden) resume();
    });
    sync();
}

installPopupAppearanceTracking();

function t(key, substitutions, fallback = '') {
    const message = browser.i18n.getMessage(key, substitutions);
    if (typeof message === 'string' && message.length > 0) {
        return message;
    }
    return fallback;
}

function localizeStaticPopupText() {
    const nodes = document.querySelectorAll('[data-i18n]');
    for (const node of nodes) {
        const key = node.getAttribute('data-i18n');
        if (!key) continue;
        const localized = t(key, undefined, '');
        if (!localized) continue;
        node.textContent = localized;
    }
}

function normalizeDiagnosticFields(fields) {
    return Object.fromEntries(
        Object.entries(fields)
            .filter(([, value]) => value !== undefined && value !== null && value !== '')
            .map(([key, value]) => [key, String(value)])
    );
}

function withTimeout(promise, timeoutMs, message = 'Operation timed out.') {
    let timer = null;
    return Promise.race([
        Promise.resolve(promise).finally(() => {
            if (timer !== null) clearTimeout(timer);
        }),
        new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error(message)), timeoutMs);
        }),
    ]);
}

// The background times out each native call by action, with room for the
// native host's slow first launch after an update. A shorter cutoff here
// reported that launch as a failure.
async function sendNativeMessage(message) {
    // The background relays so it can drop its caches around changes.
    const response = await browser.runtime.sendMessage({ action: 'safeguard:popup:nativeMessage', message });
    if (response === undefined) {
        // After a Safari relaunch the non-persistent background stays unloaded, so
        // nothing answers the relay. An unloaded background has no in-memory cache,
        // but the persisted config cache survives and would be hydrated on wake, so
        // drop it here (same key the background clears).
        const result = await browser.runtime.sendNativeMessage('application.id', message);
        await browser.storage.local.remove('safeguardConfigCacheV2');
        return result;
    }
    if (!response || response.ok !== true) {
        throw new Error((response && response.error) || 'Native message relay failed');
    }
    return response.response;
}

async function logExtensionDiagnostic(fields) {
    const normalizedFields = normalizeDiagnosticFields(fields);
    console.info('[SafeGuard] Support diagnostic', normalizedFields);
    try {
        await sendNativeMessage({
            action: 'logExtensionDiagnostic',
            fields: normalizedFields,
        }, 1200);
    } catch (error) {
        console.warn('[SafeGuard] Failed to forward support diagnostic to native log:', error, normalizedFields);
    }
}

function normalizeRules(rules) {
    return Array.from(new Set((rules || [])
        .filter((r) => typeof r === 'string')
        .map((r) => r.trim())
        .filter(Boolean)));
}

function rulesSignature(rules) {
    return normalizeRules(rules).join('\u001f');
}

function zapperMetaKey(host) {
    return `${ZAPPER_META_PREFIX}${host}`;
}

// The content script writes the pending delta into this same meta record, so
// every field it uses must survive a normalize here.
function normalizeSyncMeta(raw) {
    const source = raw && typeof raw === 'object' ? raw : {};
    const lastLocalEditAt = Number(source.lastLocalEditAt);
    const lastSyncAt = Number(source.lastSyncAt);
    const pendingSync = Boolean(source.pendingSync);
    return {
        pendingSync,
        // Null marks pending state saved before edits were kept as deltas.
        pendingAdded: !pendingSync ? [] : Array.isArray(source.pendingAdded) ? normalizeRules(source.pendingAdded) : null,
        pendingRemoved: pendingSync ? normalizeRules(source.pendingRemoved) : [],
        lastLocalEditAt: Number.isFinite(lastLocalEditAt) ? lastLocalEditAt : 0,
        lastSyncAt: Number.isFinite(lastSyncAt) ? lastSyncAt : 0,
        disabled: source.disabled === true,
    };
}

// Pending edits travel as add/remove deltas. Pushing the full local list after a
// failed sync would erase rules added from another surface (Share Sheet, another tab).
function pendingDeltaOf(meta) {
    return meta.pendingAdded === null ? null : { added: meta.pendingAdded, removed: meta.pendingRemoved };
}

function deltaKey(delta) {
    return JSON.stringify([delta.added, delta.removed]);
}

function mergeDelta(base, edit) {
    const added = new Set(base.added);
    const removed = new Set(base.removed);
    for (const selector of edit.added) {
        removed.delete(selector);
        added.add(selector);
    }
    for (const selector of edit.removed) {
        added.delete(selector);
        removed.add(selector);
    }
    return { added: [...added], removed: [...removed] };
}

async function getSyncMeta(host) {
    if (!host) return normalizeSyncMeta(null);
    try {
        const key = zapperMetaKey(host);
        const result = await browser.storage.local.get(key);
        return normalizeSyncMeta(result[key]);
    } catch {
        return normalizeSyncMeta(null);
    }
}

async function setSyncMeta(host, patch) {
    if (!host) return;
    const key = zapperMetaKey(host);
    const current = await getSyncMeta(host);
    const next = normalizeSyncMeta({
        ...current,
        ...patch,
    });
    await browser.storage.local.set({ [key]: next });
}

async function cacheZapperState(host, rules, disabled) {
    if (!host) return;
    const key = zapperStorageKey(host);
    await browser.storage.local.set({ [key]: normalizeRules(rules) });
    await setSyncMeta(host, {
        pendingSync: false,
        lastSyncAt: Date.now(),
        disabled: disabled === true,
    });
}

async function migrateLegacyZapperRulesDisabled(host, rules = null) {
    if (!host) return false;
    const key = `safeguard.zapperRulesDisabled.v1:${host}`;
    try {
        const result = await browser.storage.local.get(key);
        if (result[key] !== true) {
            return false;
        }
        if (Array.isArray(rules) && rules.length > 0) {
            await syncRulesToNative(host, rules);
        }
        const response = await setSiteZapperDisabled(host, true);
        // Keep the legacy flag unless native confirmed the write, so a failed or timed-out write retries on the next open.
        if (response && response.ok === true) await browser.storage.local.remove(key);
        return Boolean(response && response.disabled);
    } catch (error) {
        console.warn('[SafeGuard] Failed to migrate legacy Zapper state:', error);
        return false;
    }
}

function normalizeNativeZapperState(response) {
    if (!response || !Array.isArray(response.rules)) {
        return null;
    }
    return {
        rules: normalizeRules(response.rules),
        disabled: response.disabled === true,
    };
}

// Native's list is authoritative after a sync. A pending delta clears only when no
// newer edit merged into it while this sync was in flight.
async function adoptSyncedRules(host, rules, delta) {
    const normalized = normalizeRules(rules);
    await browser.storage.local.set({ [zapperStorageKey(host)]: normalized });
    const current = pendingDeltaOf(await getSyncMeta(host));
    const settled = !delta || (current !== null && deltaKey(current) === deltaKey(delta));
    await setSyncMeta(host, settled
        ? { pendingSync: false, pendingAdded: [], pendingRemoved: [], lastSyncAt: Date.now() }
        : { lastSyncAt: Date.now() });
    return normalized;
}

// A delta is merged natively; the full list rides along for relays that only forward `rules`.
async function syncRulesToNative(host, rules, delta = null) {
    if (!host) return null;
    const payload = { rules: normalizeRules(rules) };
    if (delta) {
        payload.added = normalizeRules(delta.added);
        payload.removed = normalizeRules(delta.removed);
    }
    try {
        const response = await withTimeout(browser.runtime.sendMessage({
            action: 'safeguard:zapper:syncRules',
            hostname: host,
            ...payload
        }), NATIVE_MESSAGE_TIMEOUT_MS, 'Zapper sync timed out.');
        if (response && Array.isArray(response.rules)) {
            return await adoptSyncedRules(host, response.rules, delta);
        }
        return null;
    } catch {
        try {
            const response = await sendNativeMessage({
                action: 'syncZapperRules',
                hostname: host,
                ...payload
            });
            if (response && Array.isArray(response.rules)) {
                return await adoptSyncedRules(host, response.rules, delta);
            }
        } catch {
            return null;
        }
        return null;
    }
}

async function reconcileNativeZapperState(host, response) {
    const state = normalizeNativeZapperState(response);
    if (!state) {
        return null;
    }
    const localRules = await loadZapperRules(host);
    const localSig = rulesSignature(localRules);
    const nativeSig = rulesSignature(state.rules);
    const meta = await getSyncMeta(host);
    if (meta.pendingSync && localSig !== nativeSig) {
        const reconciled = await syncRulesToNative(host, localRules, pendingDeltaOf(meta));
        const rules = Array.isArray(reconciled) ? reconciled : localRules;
        const disabled = state.disabled || await migrateLegacyZapperRulesDisabled(host, rules);
        await setSyncMeta(host, { disabled });
        return { rules, disabled };
    }
    const disabled = state.disabled || await migrateLegacyZapperRulesDisabled(host, state.rules.length === 0 ? localRules : null);
    await cacheZapperState(host, state.rules, disabled);
    return { rules: state.rules, disabled };
}

async function fetchRulesFromNative(host) {
    if (!host) return null;
    try {
        const response = await withTimeout(browser.runtime.sendMessage({
            action: 'safeguard:zapper:getRules',
            hostname: host,
        }), NATIVE_MESSAGE_TIMEOUT_MS, 'Zapper fetch timed out.');
        return await reconcileNativeZapperState(host, response);
    } catch {
        try {
            const response = await sendNativeMessage({
                action: 'getZapperRules',
                hostname: host,
            });
            return await reconcileNativeZapperState(host, response);
        } catch {
            return null;
        }
    }
}

async function getAuthoritativeZapperState(host, preloadedNative = undefined) {
    if (!host) return { rules: [], disabled: false };
    const nativeState = preloadedNative !== undefined
        ? await reconcileNativeZapperState(host, preloadedNative).catch(() => null)
        : await fetchRulesFromNative(host);
    if (nativeState && Array.isArray(nativeState.rules)) {
        return nativeState;
    }
    const localRules = await loadZapperRules(host);
    const meta = await getSyncMeta(host);
    // Only a pending edit is pushed; the cached list may be older than native's.
    if (meta.pendingSync) {
        syncRulesToNative(host, localRules, pendingDeltaOf(meta)).catch(() => {});
    }
    return {
        rules: localRules,
        disabled: meta.disabled === true,
    };
}

async function getAuthoritativeZapperRules(host) {
    return (await getAuthoritativeZapperState(host)).rules;
}

function isIpadDevice() {
    return /iPad/i.test(navigator.userAgent) || (
        navigator.platform === 'MacIntel' && Number(navigator.maxTouchPoints) > 1
    );
}

// Unfolded foldable phones (regular-width inner display) present Safari
// extension popups as an iPad-style popover even though the UA stays iPhone.
function isIosPopoverHost() {
    if (isIpadDevice()) return true;
    const screenWidth = Number(window.screen && window.screen.width);
    const screenHeight = Number(window.screen && window.screen.height);
    return Number.isFinite(screenWidth) && Number.isFinite(screenHeight)
        && Math.min(screenWidth, screenHeight) >= 600;
}

function shouldFillIosPhoneSheet() {
    return CSS.supports('-webkit-touch-callout', 'none') && !isIosPopoverHost();
}

function syncIosPopupPresentation() {
    const root = document.documentElement;
    const isTouchIos = CSS.supports('-webkit-touch-callout', 'none');
    const usePopover = isTouchIos && isIosPopoverHost();
    root.classList.toggle('ios-phone-sheet', isTouchIos && !usePopover);
    root.classList.toggle('ios-ipad-popover', usePopover);
}

syncIosPopupPresentation();
window.addEventListener('resize', syncIosPopupPresentation);

function setError(message, { scrollToTop = true } = {}) {
    const el = document.getElementById('error');
    if (!el) return;
    if (!message) {
        el.hidden = true;
        el.textContent = '';
        return;
    }
    el.hidden = false;
    el.textContent = message;
    // `#error` lives inside `.popup-sticky` above `.popup-body`, so scrolling
    // `.popup-body` is never needed on desktop or iPad popovers. Only scroll
    // the document on iPhone full-height sheets where the header scrolls away.
    if (scrollToTop && shouldFillIosPhoneSheet() && document.scrollingElement) {
        document.scrollingElement.scrollTop = 0;
    }
}

function replaceChildrenPreservingScroll(container, nodes) {
    const popupBody = document.querySelector('.popup-body');
    const bodyScrollTop = popupBody ? popupBody.scrollTop : 0;
    const docScroller = document.scrollingElement;
    const docScrollTop = docScroller ? docScroller.scrollTop : 0;
    if (typeof container.replaceChildren === 'function') {
        container.replaceChildren(...nodes);
    } else {
        container.innerHTML = '';
        for (const node of nodes) container.appendChild(node);
    }
    if (popupBody && popupBody.scrollTop !== bodyScrollTop) {
        popupBody.scrollTop = bodyScrollTop;
    }
    if (docScroller && docScroller.scrollTop !== docScrollTop) {
        docScroller.scrollTop = docScrollTop;
    }
}

function setStatus(text, kind = 'neutral') {
    const statusEl = document.getElementById('blocking-status');
    if (!statusEl) return;
    statusEl.textContent = text;
    statusEl.title = text;
    statusEl.setAttribute('aria-label', text);
    statusEl.classList.remove('is-active', 'is-disabled', 'is-paused', 'is-neutral', 'is-error');
    if (kind === 'active') statusEl.classList.add('is-active');
    else if (kind === 'disabled') statusEl.classList.add('is-disabled');
    else if (kind === 'paused') statusEl.classList.add('is-paused');
    else if (kind === 'error') statusEl.classList.add('is-error');
    else statusEl.classList.add('is-neutral');
}

let filterUpdatePollPromise = null;
let filterUpdatePollToken = 0;

let filterUpdateDoneTimer = null;

// The button shows progress and success; the line under the actions only
// explains a failure.
function renderFilterUpdateStatus(snapshot) {
    const button = document.getElementById('update-filters');
    const statusEl = document.getElementById('filter-update-status');
    if (!button || !statusEl) return;

    const state = snapshot && typeof snapshot.state === 'string' ? snapshot.state : 'idle';
    const running = state === 'running';
    // The checkmark marks an update finishing while the popup is open, not
    // the result of one that finished earlier.
    const done = (state === 'succeeded' || state === 'no_change') && button.classList.contains('is-running');
    clearTimeout(filterUpdateDoneTimer);
    button.disabled = running;
    button.classList.toggle('is-running', running);
    button.classList.toggle('is-done', done);
    if (running) button.setAttribute('aria-busy', 'true');
    else button.removeAttribute('aria-busy');
    if (done) {
        filterUpdateDoneTimer = setTimeout(() => button.classList.remove('is-done'), 2000);
    }

    statusEl.hidden = state !== 'failed';
    statusEl.classList.toggle('is-error', state === 'failed');
    statusEl.textContent = state === 'failed'
        ? snapshot.error || t('popup_error_filter_update', undefined, 'Filter update failed.')
        : '';
}

async function getFilterUpdateStatus() {
    const response = await withTimeout(
        browser.runtime.sendMessage({ action: 'safeguard:filterUpdate:getStatus' }),
        NATIVE_MESSAGE_TIMEOUT_MS,
        'Filter update status timed out.'
    );
    if (!response || response.ok !== true || typeof response.state !== 'string') {
        throw new Error((response && response.error) || 'Invalid filter update status.');
    }
    return response;
}

async function pollFilterUpdateStatus() {
    if (filterUpdatePollPromise) return filterUpdatePollPromise;
    const token = ++filterUpdatePollToken;
    filterUpdatePollPromise = (async () => {
        let waitingForStart = 5;
        for (let attempt = 0; attempt < FILTER_UPDATE_POLL_ATTEMPTS; attempt += 1) {
            if (token !== filterUpdatePollToken) return null;
            const snapshot = await getFilterUpdateStatus();
            if (snapshot.state === 'running') {
                waitingForStart = 0;
                renderFilterUpdateStatus(snapshot);
            } else if (snapshot.state === 'idle' && waitingForStart > 0) {
                // The XPC acknowledgement can arrive just before the shared status write.
                waitingForStart -= 1;
                renderFilterUpdateStatus({ state: 'running' });
            } else {
                renderFilterUpdateStatus(snapshot);
                return snapshot;
            }
            await sleep(FILTER_UPDATE_POLL_INTERVAL_MS);
        }
        throw new Error(t('popup_error_filter_update', undefined, 'Filter update status is unavailable.'));
    })().finally(() => {
        filterUpdatePollPromise = null;
    });
    return filterUpdatePollPromise;
}

async function refreshFilterUpdateStatus() {
    try {
        const snapshot = await getFilterUpdateStatus();
        renderFilterUpdateStatus(snapshot);
        if (snapshot.state === 'running') {
            await pollFilterUpdateStatus();
        }
    } catch (error) {
        console.warn('[SafeGuard] Filter update status unavailable:', error);
    }
}

async function startFilterUpdate() {
    const button = document.getElementById('update-filters');
    if (!button || button.disabled) return;
    setError('');
    renderFilterUpdateStatus({ state: 'running' });
    try {
        const response = await withTimeout(
            browser.runtime.sendMessage({ action: 'safeguard:filterUpdate:start' }),
            NATIVE_MESSAGE_TIMEOUT_MS,
            'Filter update start timed out.'
        );
        if (!response || response.ok !== true || response.state !== 'running') {
            throw new Error((response && response.error) || t('popup_error_filter_update_start', undefined, 'Could not start filter update.'));
        }
        await pollFilterUpdateStatus();
    } catch (error) {
        console.error('[SafeGuard] Filter update failed:', error);
        renderFilterUpdateStatus({
            state: 'failed',
            error: (error && error.message) || t('popup_error_filter_update', undefined, 'Filter update failed.'),
        });
    }
}

// Hands a safeguard:// URL to the page's tab. Navigating the popup itself works on
// iPhone, but an iPad popover opens it as an empty new tab instead.
async function openSafeGuardApp(host) {
    const url = `safeguard://${host}`;
    const tab = await getActiveTab();
    if (!hasTabId(tab)) {
        window.location.href = url;
        return;
    }
    await browser.tabs.update(tab.id, { url });
    window.close();
}

function openAppFromHeader() {
    return openAppWindow('filters');
}

function openSiteOverridesFromFooter(targetHost) {
    return openAppWindow('websites', targetHost);
}

function hasTabId(tab) {
    return Boolean(tab && tab.id !== undefined && tab.id !== null);
}

function hasUsableHttpUrl(tab) {
    if (!tab || typeof tab.url !== 'string' || tab.url.length === 0) return false;
    try {
        const url = new URL(tab.url);
        return (url.protocol === 'http:' || url.protocol === 'https:') && Boolean(url.hostname);
    } catch {
        return false;
    }
}

function parsePopupTabId() {
    try {
        const raw = new URLSearchParams((typeof window !== 'undefined' && window.location && window.location.search) || '').get('tabId');
        if (!raw || !/^\d+$/.test(raw)) return null;
        const parsed = Number(raw);
        return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
    } catch {
        return null;
    }
}

let boundTabId = parsePopupTabId();

// Prefer the tabId bound to this popup's action URL (#1113) so Safari's
// frontmost-window/profile desync cannot point the popup at another window's
// tab. Wider queries remain only for popups opened without a tabId or when the
// popup's own window reports no active tab (iPad popovers).
async function getActiveTab() {
    if (boundTabId !== null && browser.tabs && typeof browser.tabs.get === 'function') {
        try {
            const boundTab = await browser.tabs.get(boundTabId);
            if (hasTabId(boundTab)) return boundTab;
        } catch {
            boundTabId = null;
        }
    }
    const queries = [
        { active: true, currentWindow: true },
        { active: true, lastFocusedWindow: true },
        { active: true },
    ];
    for (const query of queries) {
        const tab = ((await browser.tabs.query(query)) || []).find(hasTabId);
        if (!tab) continue;
        if (hasUsableHttpUrl(tab)) return tab;
        try {
            return await browser.tabs.get(tab.id);
        } catch {
            return tab;
        }
    }
    return null;
}

async function getActiveTabWithRetry() {
    for (let attempt = 0; attempt < SUPPORT_PROBE_ATTEMPTS; attempt += 1) {
        const activeTab = await getActiveTab();
        if (hasUsableHttpUrl(activeTab)) {
            return activeTab;
        }
        if (attempt + 1 < SUPPORT_PROBE_ATTEMPTS) {
            await sleep(SUPPORT_PROBE_RETRY_DELAY_MS);
        }
    }

    return getActiveTab();
}

function getPageSupport(tab) {
    if (!tab || !tab.id || typeof tab.url !== 'string' || tab.url.length === 0) {
        return { supported: false, host: '' };
    }

    try {
        const url = new URL(tab.url);
        const supported = (url.protocol === 'http:' || url.protocol === 'https:') && Boolean(url.hostname);
        return {
            supported,
            host: supported ? url.hostname : '',
        };
    } catch {
        return { supported: false, host: '' };
    }
}

function isSuccessfulTabMessageResponse(response) {
    return Boolean(response && response.ok === true);
}

function isSupportedProbeResponse(response) {
    return Boolean(
        isSuccessfulTabMessageResponse(response) &&
        (response.protocol === 'http:' || response.protocol === 'https:') &&
        typeof response.host === 'string' &&
        response.host.length > 0
    );
}

function isZapperCommandResponse(response) {
    return Boolean(
        isSuccessfulTabMessageResponse(response) &&
        response.handledBy === 'zapper-content'
    );
}

async function sendTabMessageWithRetry(tabId, message, { attempts = SUPPORT_PROBE_ATTEMPTS, timeoutMs = null, validateResponse = isSuccessfulTabMessageResponse, frameId = TOP_FRAME_ID } = {}) {
    if (!tabId) throw new Error('Missing tab');
    let lastError = null;
    const maxAttempts = Math.max(1, attempts);

    for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
        try {
            const messageOptions = typeof frameId === 'number' ? { frameId } : undefined;
            const messagePromise = messageOptions
                ? browser.tabs.sendMessage(tabId, message, messageOptions)
                : browser.tabs.sendMessage(tabId, message);
            const response = timeoutMs === null
                ? await messagePromise
                : await withTimeout(messagePromise, timeoutMs, 'Tab message timed out.');

            if (!validateResponse || validateResponse(response)) {
                return response;
            }

            lastError = new Error('Unexpected tab message response.');
        } catch (error) {
            lastError = error;
        }

        if (attempt + 1 < maxAttempts) {
            await sleep(SUPPORT_PROBE_RETRY_DELAY_MS);
        }
    }

    throw lastError || new Error('Failed to deliver tab message.');
}

async function injectZapperContentScript(tabId) {
    if (!tabId || !browser.scripting || typeof browser.scripting.executeScript !== 'function') {
        return false;
    }
    try {
        await browser.scripting.executeScript({
            target: { tabId, frameIds: [TOP_FRAME_ID] },
            files: ['zapper-content.js', 'zapper-picker.js'],
        });
        return true;
    } catch (frameError) {
        try {
            await browser.scripting.executeScript({
                target: { tabId },
                files: ['zapper-content.js', 'zapper-picker.js'],
            });
            return true;
        } catch {
            console.warn('[SafeGuard] On-demand zapper injection failed:', frameError);
            return false;
        }
    }
}

async function activateZapperInTab(tabId) {
    // Popup only enables Activate after confirming the site and zapper are active
    // (including direct native fallback when Safari 17.5 leaves the background asleep, #1041).
    const message = { type: 'safeguard:zapper:activate', verifiedSiteActive: true };
    const injectedUpfront = await injectZapperContentScript(tabId);
    try {
        return await sendTabMessageWithRetry(tabId, message, {
            validateResponse: isZapperCommandResponse,
        });
    } catch (initialError) {
        // When permission is granted on demand (e.g. a second Safari profile
        // or a tab opened before enabling Safe Guard), zapper-content.js may not
        // have been injected at page load.
        if (!injectedUpfront) {
            const injected = await injectZapperContentScript(tabId);
            if (injected) {
                try {
                    return await sendTabMessageWithRetry(tabId, message, {
                        validateResponse: isZapperCommandResponse,
                    });
                } catch {
                    return await sendTabMessageWithRetry(tabId, message, {
                        validateResponse: isZapperCommandResponse,
                        frameId: null,
                    });
                }
            }
        }
        try {
            return await sendTabMessageWithRetry(tabId, message, {
                validateResponse: isZapperCommandResponse,
                frameId: null,
            });
        } catch {
            throw initialError;
        }
    }
}

async function probeTabSupport(tabId, { attempts = SUPPORT_PROBE_ATTEMPTS, timeoutMs = SUPPORT_PROBE_TIMEOUT_MS } = {}) {
    if (!tabId) return null;

    try {
        const response = await sendTabMessageWithRetry(tabId, { type: 'safeguard:pageSupportProbe' }, {
            attempts,
            timeoutMs,
            validateResponse: isSupportedProbeResponse,
        });
        return {
            ok: true,
            host: response.host,
            protocol: response.protocol,
            visible: typeof response.visible === 'boolean' ? response.visible : undefined,
            hasFocus: typeof response.hasFocus === 'boolean' ? response.hasFocus : undefined,
        };
    } catch {
        return null;
    }
}

// If Safari handed the popup a tab from a hidden window (such as a Private
// Browsing tab behind a regular/profile tab on iOS), check whether another
// active tab is actually visible on screen (#1113).
async function findVisibleActiveTab(excludeTabId) {
    let activeTabs = [];
    try {
        activeTabs = (await browser.tabs.query({ active: true })) || [];
    } catch {
        return null;
    }
    const candidates = activeTabs.filter((candidate) => (
        hasTabId(candidate) &&
        candidate.id !== excludeTabId &&
        (hasUsableHttpUrl(candidate) || typeof candidate.url !== 'string' || candidate.url.length === 0)
    ));
    if (candidates.length === 0) return null;

    const probed = await Promise.all(candidates.map(async (candidate) => ({
        tab: candidate,
        probe: await probeTabSupport(candidate.id, { attempts: 1, timeoutMs: 300 }),
    })));
    const visibleMatches = probed.filter(({ probe }) => probe && probe.visible === true);
    if (visibleMatches.length === 0) return null;
    const focusedMatch = visibleMatches.find(({ probe }) => probe.hasFocus === true);
    return (focusedMatch || visibleMatches[0]).tab;
}

function zapperStorageKey(host) {
    return `${ZAPPER_STORAGE_PREFIX}${host}`;
}

async function getZapperCount(host) {
    if (!host) return 0;
    const key = zapperStorageKey(host);
    const result = await browser.storage.local.get(key);
    return Array.isArray(result[key]) ? result[key].length : 0;
}

function renderZapperCount(host, count) {
    const countEl = document.getElementById('zapper-count');
    const clearBtn = document.getElementById('zapper-clear');
    if (countEl) countEl.textContent = host ? String(count) : '—';
    if (clearBtn) clearBtn.disabled = count === 0;
}

async function updateZapperCount(host) {
    const count = await getZapperCount(host);
    renderZapperCount(host, count);
    return count;
}

async function loadZapperRules(host) {
    if (!host) return [];
    try {
        const key = zapperStorageKey(host);
        const result = await browser.storage.local.get(key);
        const rules = Array.isArray(result[key]) ? result[key] : [];
        return rules
            .filter((r) => typeof r === 'string')
            .map((r) => r.trim())
            .filter(Boolean);
    } catch (error) {
        console.warn('[SafeGuard] Failed to load zapper rules:', error);
        return [];
    }
}

// `edit` lists the selectors this change added and removed; only that delta is
// sent, so a stale popup list cannot erase rules saved elsewhere.
async function saveZapperRules(host, rules, edit) {
    if (!host) return;
    const normalized = normalizeRules(rules);
    const meta = await getSyncMeta(host);
    const legacyPending = meta.pendingSync && meta.pendingAdded === null;
    const pending = legacyPending ? null : mergeDelta(pendingDeltaOf(meta) || { added: [], removed: [] }, edit);
    await browser.storage.local.set({ [zapperStorageKey(host)]: normalized });
    await setSyncMeta(host, {
        pendingSync: true,
        pendingAdded: pending ? pending.added : null,
        pendingRemoved: pending ? pending.removed : [],
        lastLocalEditAt: Date.now(),
    });
    await syncRulesToNative(host, normalized, pending);
}

async function notifyZapperRulesChanged(tabId) {
    if (!tabId) return;
    try {
        await browser.tabs.sendMessage(tabId, { type: 'safeguard:zapper:reloadRules' }, { frameId: TOP_FRAME_ID });
    } catch {
        // Content script may not be reachable on certain pages; ignore.
    }
}

let zapperRulesExpanded = false;
let userscriptsExpanded = false;
let filterListsExpanded = false;
let currentSiteFilterLists = { lists: [] };
let lastCosmeticState = { enabled: null, globalEnabled: true, overrideState: 'none' };
let lastNoAutoplayState = { enabled: false, siteAllowed: false, globalEnabled: false, overrideState: 'none' };
let currentZapperRules = [];
let currentPageUserScripts = [];
let host = '';
let tab = null;
let siteToggleGeneration = 0;
let siteToggleInFlight = false;

function disclosureDurationMs(panel) {
    try {
        const raw = getComputedStyle(panel).transitionDuration || '0s';
        const seconds = parseFloat(raw.split(',')[0]);
        return Number.isFinite(seconds) && seconds > 0 ? Math.round(seconds * 1000) : 0;
    } catch {
        return 0;
    }
}

function setDisclosureInert(panel, inert) {
    if ('inert' in panel) {
        panel.inert = inert;
        if (!inert) panel.removeAttribute('aria-hidden');
        return;
    }
    if (inert) {
        panel.setAttribute('aria-hidden', 'true');
    } else {
        panel.removeAttribute('aria-hidden');
    }
}

function setDisclosureOpen(panel, open, toggle) {
    if (!panel) return;

    const alreadyOpen = !panel.hidden && panel.classList.contains('is-open');
    const alreadyClosed = panel.hidden && !panel.classList.contains('is-open');
    if (open && alreadyOpen) return;
    if (!open && alreadyClosed) return;

    const token = (Number(panel.dataset.disclosureToken) || 0) + 1;
    panel.dataset.disclosureToken = String(token);

    if (panel._disclosureOnEnd) {
        panel.removeEventListener('transitionend', panel._disclosureOnEnd);
        panel._disclosureOnEnd = null;
    }
    if (panel._disclosureTimer) {
        clearTimeout(panel._disclosureTimer);
        panel._disclosureTimer = 0;
    }

    if (open) {
        setDisclosureInert(panel, false);
        panel.hidden = false;
        if (disclosureDurationMs(panel) === 0) {
            panel.classList.add('is-open');
            return;
        }
        panel.classList.remove('is-open');
        requestAnimationFrame(() => {
            if (Number(panel.dataset.disclosureToken) !== token) return;
            requestAnimationFrame(() => {
                if (Number(panel.dataset.disclosureToken) !== token) return;
                panel.classList.add('is-open');
            });
        });
        return;
    }

    setDisclosureInert(panel, true);
    if (toggle && panel.contains(document.activeElement)) {
        toggle.focus();
    }

    const hide = () => {
        if (Number(panel.dataset.disclosureToken) !== token) return;
        if (panel._disclosureOnEnd) {
            panel.removeEventListener('transitionend', panel._disclosureOnEnd);
            panel._disclosureOnEnd = null;
        }
        if (panel._disclosureTimer) {
            clearTimeout(panel._disclosureTimer);
            panel._disclosureTimer = 0;
        }
        panel.hidden = true;
        panel.classList.remove('is-open');
    };

    const durationMs = disclosureDurationMs(panel);
    if (durationMs === 0) {
        hide();
        return;
    }

    panel.classList.remove('is-open');
    panel._disclosureOnEnd = (event) => {
        if (event.target !== panel) return;
        hide();
    };
    panel.addEventListener('transitionend', panel._disclosureOnEnd);
    panel._disclosureTimer = setTimeout(hide, durationMs + 50);
}

function setRulesExpanded(expanded) {
    zapperRulesExpanded = expanded;
    const toggle = document.getElementById('zapper-rules-toggle');
    if (toggle) toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    setDisclosureOpen(document.getElementById('zapper-rules-panel'), expanded, toggle);
}

function setUserscriptsExpanded(expanded) {
    userscriptsExpanded = expanded;
    const toggle = document.getElementById('userscripts-toggle');
    const list = document.getElementById('userscripts-list');
    const empty = document.getElementById('userscripts-empty');
    const hasScripts = currentPageUserScripts.length > 0;
    if (toggle) toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    if (list) list.hidden = !hasScripts;
    if (empty) empty.hidden = hasScripts;
    setDisclosureOpen(document.getElementById('userscripts-panel'), expanded, toggle);
}

function setFilterListsExpanded(expanded) {
    filterListsExpanded = expanded;
    const toggle = document.getElementById('filter-lists-toggle');
    const list = document.getElementById('filter-lists-list');
    const empty = document.getElementById('filter-lists-empty');
    const hasItems = currentSiteFilterLists.lists.length > 0;
    if (toggle) toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    if (list) list.hidden = !hasItems;
    if (empty) empty.hidden = hasItems;
    setDisclosureOpen(document.getElementById('filter-lists-panel'), expanded, toggle);
}

function renderSiteFilterLists(data, locked) {
    const safe = data && typeof data === 'object' ? data : { lists: [] };
    currentSiteFilterLists = {
        lists: Array.isArray(safe.lists) ? safe.lists : [],
    };
    const countEl = document.getElementById('filter-lists-count');
    const listEl = document.getElementById('filter-lists-list');
    const emptyEl = document.getElementById('filter-lists-empty');

    const totalLists = currentSiteFilterLists.lists.length;
    const enabledLists = currentSiteFilterLists.lists.filter((item) => item.enabled).length;
    if (countEl) {
        countEl.textContent = totalLists > 0 ? `${enabledLists}/${totalLists}` : '';
    }
    if (!listEl) return;

    if (totalLists === 0) {
        listEl.dataset.viewMode = '';
        replaceChildrenPreservingScroll(listEl, []);
        listEl.hidden = true;
        if (emptyEl) emptyEl.hidden = false;
        return;
    }

    const expectedEntries = [];
    let lastCat = '';
    for (const item of currentSiteFilterLists.lists) {
        if (item.categoryName !== lastCat) {
            lastCat = item.categoryName;
            expectedEntries.push({
                kind: 'heading',
                key: `head:${item.categoryName}`,
                title: item.categoryName,
            });
        }
        const sub = item.overridden
            ? (item.enabled ? t('popup_override_on_site', undefined, 'On for this site only') : t('popup_override_off_site', undefined, 'Off on this site'))
            : '';
        expectedEntries.push({
            kind: 'row',
            key: `list:${item.id}`,
            title: item.name,
            subtitle: sub,
            checked: Boolean(item.enabled),
            dataAttr: 'data-filter-id',
            dataVal: item.id,
            disabled: Boolean(locked),
        });
    }

    // Patch existing rows in place when structure is unchanged so switch
    // animations, keyboard focus, and scroll position stay intact.
    const existingChildren = Array.from(listEl.children || []);
    const canPatchInPlace = listEl.dataset.viewMode === 'lists'
        && existingChildren.length === expectedEntries.length
        && expectedEntries.every((entry, idx) => existingChildren[idx].dataset.scopeKey === entry.key);

    if (canPatchInPlace) {
        for (let idx = 0; idx < expectedEntries.length; idx += 1) {
            const entry = expectedEntries[idx];
            if (entry.kind !== 'row') continue;
            const row = existingChildren[idx];
            const textWrap = row.children && row.children[0];
            if (textWrap && textWrap.children) {
                const nameEl = textWrap.children[0];
                if (nameEl) nameEl.textContent = entry.title;
                let subEl = textWrap.children[1] || null;
                if (entry.subtitle) {
                    if (!subEl) {
                        subEl = document.createElement('div');
                        subEl.className = 'override-caption';
                        textWrap.appendChild(subEl);
                    }
                    subEl.textContent = entry.subtitle;
                    subEl.hidden = false;
                } else if (subEl) {
                    subEl.textContent = '';
                    subEl.hidden = true;
                }
            }
            const sw = row.children && row.children[1];
            const input = sw && sw.children && sw.children[0];
            if (input) {
                input.checked = entry.checked;
                input.disabled = entry.disabled;
            }
        }
        listEl.hidden = false;
        if (emptyEl) emptyEl.hidden = true;
        return;
    }

    const buildSwitchRow = ({ key, title, subtitle, checked, dataAttr, dataVal, disabled }) => {
        const row = document.createElement('div');
        row.className = 'userscript-row';
        row.dataset.scopeKey = key;

        const textWrap = document.createElement('div');
        textWrap.className = 'userscript-text';
        const nameEl = document.createElement('div');
        nameEl.className = 'userscript-name';
        nameEl.textContent = title;
        textWrap.appendChild(nameEl);
        if (subtitle) {
            const subEl = document.createElement('div');
            subEl.className = 'override-caption';
            subEl.textContent = subtitle;
            textWrap.appendChild(subEl);
        }

        const sw = document.createElement('label');
        sw.className = 'switch';
        const input = document.createElement('input');
        input.type = 'checkbox';
        input.className = 'filter-scope-toggle';
        input.checked = Boolean(checked);
        input.disabled = Boolean(disabled);
        input.setAttribute(dataAttr, dataVal);
        input.setAttribute('aria-label', title);
        const slider = document.createElement('span');
        slider.className = 'slider';
        slider.setAttribute('aria-hidden', 'true');
        sw.appendChild(input);
        sw.appendChild(slider);

        row.appendChild(textWrap);
        row.appendChild(sw);
        return row;
    };

    const nextNodes = [];
    for (const entry of expectedEntries) {
        if (entry.kind === 'heading') {
            const head = document.createElement('div');
            head.className = 'filter-cat-heading';
            head.dataset.scopeKey = entry.key;
            head.textContent = entry.title;
            nextNodes.push(head);
        } else {
            nextNodes.push(buildSwitchRow(entry));
        }
    }

    listEl.dataset.viewMode = 'lists';
    replaceChildrenPreservingScroll(listEl, nextNodes);
    listEl.hidden = false;
    if (emptyEl) emptyEl.hidden = true;
}

function renderZapperRules(rules) {
    const container = document.getElementById('zapper-rules');
    if (!container) return;

    if (!rules.length) {
        const empty = document.createElement('div');
        empty.className = 'rule-empty';
        empty.textContent = t('popup_rules_empty', undefined, 'No rules');
        replaceChildrenPreservingScroll(container, [empty]);
        return;
    }

    const nextNodes = [];
    for (let index = 0; index < rules.length; index += 1) {
        const rule = rules[index];
        const row = document.createElement('div');
        row.className = 'rule-row';

        const text = document.createElement('div');
        text.className = 'rule-text';
        text.textContent = rule;

        const del = document.createElement('button');
        del.type = 'button';
        del.className = 'rule-delete';
        del.setAttribute('data-index', String(index));
        del.setAttribute('aria-label', t('popup_rule_delete_aria', undefined, 'Delete rule'));
        del.innerHTML = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" aria-hidden="true"><path d="M4.5 4.5 11.5 11.5M11.5 4.5 4.5 11.5"/></svg>';

        row.appendChild(text);
        row.appendChild(del);
        nextNodes.push(row);
    }
    replaceChildrenPreservingScroll(container, nextNodes);
}

function normalizeBlockingPausedState(response) {
    if (!response || typeof response.paused !== 'boolean' ||
        typeof response.filtersPaused !== 'boolean' ||
        typeof response.userScriptsPaused !== 'boolean' ||
        typeof response.elementZapperPaused !== 'boolean' ||
        typeof response.resumeAvailable !== 'boolean') {
        return null;
    }
    return response;
}

async function getBlockingPausedState() {
    try {
        const response = await sendNativeMessage({
            action: 'getBlockingPausedState',
        });
        const normalized = normalizeBlockingPausedState(response);
        if (!normalized) {
            throw new Error('Invalid pause state response');
        }
        return normalized;
    } catch (error) {
        console.error('[SafeGuard] Failed to get pause state:', error);
        return { error: String((error && error.message) || error) };
    }
}

async function getResumeRequestStatus() {
    try {
        const response = await sendNativeMessage({
            action: 'getResumeRequestStatus',
        });
        if (!response || response.ok !== true || typeof response.status !== 'string') {
            return null;
        }
        return response;
    } catch (error) {
        console.warn('[SafeGuard] Resume status unavailable:', error);
        return null;
    }
}

async function resumeBlocking() {
    let response;
    try {
        response = await sendNativeMessage({
            action: 'resumeBlocking',
        }, 10000);
    } catch (error) {
        console.warn('[SafeGuard] Containing app did not answer resume request:', error);
        return { status: 'unavailable' };
    }
    if (!response || response.ok !== true) {
        throw new Error((response && response.error) || 'Resume request failed');
    }
    if (response.status === 'succeeded' && response.paused === false) {
        return { status: 'succeeded' };
    }
    // A wake failure only means the app was not launched by this request. Keep polling
    // briefly because a resident containing app can still consume the Darwin request.
    if (typeof response.status !== 'string') {
        return { status: 'unavailable' };
    }

    for (let attempt = 0; attempt < 20; attempt += 1) {
        await sleep(300);
        const status = await getResumeRequestStatus();
        if (!status) continue;
        if (status.status === 'succeeded' && status.paused === false) {
            return { status: 'succeeded' };
        }
        if (status.status === 'failed') {
            throw new Error(status.error || 'Resume request failed');
        }
    }
    // A pending request means the extension bridge is alive, but the containing app
    // may be terminated. Do not claim Active; leave the paused UI authoritative.
    return { status: 'unavailable' };
}

// Content Filtering (#835) reads and writes
// the filter-only list, so userscripts and the zapper keep their own
// switches. A site on the master whitelist reports disabled too, since
// filtering is off there as well, and the switch stays locked for it.
let siteWhitelisted = false;
let allSiteComponentsDisabled = null;

function normalizeSiteDisabledState(response) {
    const whitelisted = Boolean(response && response.whitelisted);
    return {
        disabled: Boolean(response && (response.disabled || whitelisted)),
        whitelisted,
        allDisabled: typeof response?.allDisabled === 'boolean' ? response.allDisabled : null,
    };
}

// `disabled` and `allDisabled` are null when the state could not be read.
async function getSiteDisabledState(host) {
    if (!host) return { disabled: false, whitelisted: false, allDisabled: null };
    try {
        const response = await sendNativeMessage({
            action: 'getSiteFilterDisabledState',
            host,
        });
        return normalizeSiteDisabledState(response);
    } catch (error) {
        console.error('[SafeGuard] Failed to get disabled state:', error);
        return { disabled: null, whitelisted: false, allDisabled: null };
    }
}

async function readSiteDisabledStateAfterTimeout(targetHost, allComponents = false) {
    const field = allComponents ? 'allDisabled' : 'disabled';
    let state = await getSiteDisabledState(targetHost);
    for (let attempt = 0; attempt < 2 && typeof state[field] !== 'boolean'; attempt += 1) {
        await sleep(300);
        state = await getSiteDisabledState(targetHost);
    }
    return state[field];
}

async function setSiteDisabledState(host, disabled, allComponents = false) {
    if (!host) return;
    const response = await sendNativeMessage({
        action: allComponents ? 'setAllSiteComponentsDisabled' : 'setSiteFilterDisabledState',
        host,
        disabled: Boolean(disabled),
    }, 10000);
    if (!response || response.error || (allComponents && response.ok !== true)) {
        throw new Error(response?.error || 'Invalid site state response');
    }
    return response;
}

async function setUserScriptsSiteDisabled(host, disabled) {
    if (!host) return { ok: false, disabled: false };
    const response = await sendNativeMessage({
        action: 'setUserScriptsSiteDisabled',
        host,
        disabled: Boolean(disabled),
    }, 5000);
    if (!response || response.ok !== true || typeof response.disabled !== 'boolean') {
        throw new Error((response && response.error) || 'Invalid userscripts site state response');
    }
    try {
        await browser.runtime.sendMessage({ action: 'safeguard:clearCache' });
    } catch (error) {
        console.warn('[SafeGuard] Failed to clear cache after userscripts site change:', error);
    }
    return response;
}

async function setSiteZapperDisabled(host, disabled) {
    if (!host) return { ok: false, disabled: false };
    const response = await sendNativeMessage({
        action: 'setSiteZapperDisabled',
        hostname: host,
        disabled: Boolean(disabled),
    }, 10000);
    if (!response || response.ok !== true || typeof response.disabled !== 'boolean') {
        throw new Error((response && response.error) || 'Invalid Zapper state response');
    }
    const nextDisabled = response.disabled;
    await setSyncMeta(host, { disabled: nextDisabled });
    return response;
}

function normalizeSiteFilterLists(response) {
    if (!response || response.ok !== true) return { lists: [] };
    return {
        lists: Array.isArray(response.lists) ? response.lists : [],
    };
}

async function getSiteFilterLists(targetHost) {
    if (!targetHost) return { lists: [] };
    try {
        const response = await sendNativeMessage({
            action: 'getSiteFilterLists',
            host: targetHost,
        });
        return normalizeSiteFilterLists(response);
    } catch (error) {
        console.warn('[SafeGuard] Failed to get site filter lists:', error);
        return { lists: [] };
    }
}

async function setSiteFilterListState(targetHost, filterId, enabled) {
    const response = await sendNativeMessage({
        action: 'setSiteFilterListState',
        host: targetHost,
        filterId,
        enabled: Boolean(enabled),
    }, 10000);
    if (!response || response.ok !== true) {
        throw new Error((response && response.error) || 'Failed to update filter list');
    }
    return response;
}

function normalizeSiteCosmeticFilteringState(response) {
    if (!response || typeof response.enabled !== 'boolean') {
        return { enabled: null, globalEnabled: true, overrideState: 'none' };
    }
    return {
        enabled: response.enabled,
        globalEnabled: response.globalEnabled !== false,
        overrideState: typeof response.overrideState === 'string' ? response.overrideState : 'none',
    };
}

async function getSiteCosmeticFilteringState(host) {
    if (!host) return { enabled: false, globalEnabled: true, overrideState: 'none' };
    try {
        const response = await sendNativeMessage({
            action: 'getSiteCosmeticFilteringState',
            host,
        });
        return normalizeSiteCosmeticFilteringState(response);
    } catch (error) {
        console.error('[SafeGuard] Failed to get cosmetic filtering state:', error);
        return { enabled: null, globalEnabled: true, overrideState: 'none' };
    }
}

async function setSiteCosmeticFilteringState(host, enabled, options = {}) {
    if (!host) return;
    const message = {
        action: 'setSiteCosmeticFilteringState',
        host,
        enabled: Boolean(enabled),
    };
    if (options.reset === true) message.reset = true;
    const response = await sendNativeMessage(message, 10000);
    if (!response || response.ok !== true || typeof response.enabled !== 'boolean') {
        throw new Error((response && response.error) || 'Invalid cosmetic filtering state response');
    }
    return response;
}

function sleep(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
}

async function reloadActiveTab(tabId) {
    if (!tabId) return;
    try {
        await browser.tabs.reload(tabId, { bypassCache: true });
    } catch (error) {
        try {
            await browser.tabs.reload(tabId);
        } catch (fallbackError) {
            console.warn('[SafeGuard] Failed to reload tab:', fallbackError);
        }
    }
}

async function isMacPlatform() {
    try {
        const info = await browser.runtime.getPlatformInfo();
        return typeof info?.os === 'string' && info.os === 'mac';
    } catch (error) {
        console.warn('[SafeGuard] Failed to get platform info:', error);
        return false;
    }
}
function getClosestTarget(event, selector) {
    if (!event || !event.target || !event.target.closest) return null;
    return event.target.closest(selector);
}

function renderUserscriptCommands(commands) {
    const container = document.getElementById('userscript-commands');
    if (!container) return;

    if (!Array.isArray(commands) || commands.length === 0) {
        replaceChildrenPreservingScroll(container, []);
        container.hidden = true;
        return;
    }

    const list = document.createElement('div');
    list.className = 'command-list';

    for (const command of commands) {
        if (!command || typeof command.caption !== 'string' || !command.caption.trim()) continue;

        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'btn command-btn';
        button.setAttribute('data-bridge-id', command.bridgeId);
        button.setAttribute('data-command-id', command.commandId);
        button.setAttribute('data-frame-id', String(typeof command.frameId === 'number' ? command.frameId : 0));

        const label = document.createElement('span');
        label.className = 'command-label';
        label.textContent = command.caption;
        button.appendChild(label);

        const metaParts = [];
        if (typeof command.scriptName === 'string' && command.scriptName.trim()) metaParts.push(command.scriptName.trim());
        if (typeof command.frameId === 'number' && command.frameId !== 0) metaParts.push(`#${command.frameId}`);
        if (typeof command.title === 'string' && command.title.trim()) metaParts.push(command.title.trim());
        if (metaParts.length > 0) {
            const meta = document.createElement('span');
            meta.className = 'command-meta';
            meta.textContent = metaParts.join(', ');
            button.appendChild(meta);
        }

        list.appendChild(button);
    }

    if (list.childElementCount === 0) {
        replaceChildrenPreservingScroll(container, []);
        container.hidden = true;
        return;
    }

    replaceChildrenPreservingScroll(container, [list]);
    container.hidden = false;
}

async function fetchUserscriptCommands(tabId) {
    if (!tabId) return [];
    try {
        const response = await browser.runtime.sendMessage({
            action: 'safeguard:menu:getCommands',
            tabId,
        });
        if (!response || !Array.isArray(response.commands)) {
            return [];
        }
        return response.commands.filter((command) => (
            command
            && typeof command.bridgeId === 'string'
            && typeof command.commandId === 'string'
            && typeof command.caption === 'string'
            && command.caption.trim().length > 0
        ));
    } catch (error) {
        console.warn('[SafeGuard] Failed to fetch userscript commands:', error);
        return [];
    }
}

let userScriptsSiteDisabled = false;

function normalizePageUserScripts(response) {
    if (!response || !Array.isArray(response.userScripts)) {
        return { scripts: [], siteDisabled: false };
    }
    return {
        siteDisabled: response.siteDisabled === true,
        scripts: response.userScripts.filter((script) => (
            script
            && typeof script.id === 'string'
            && typeof script.name === 'string'
            && script.name.trim().length > 0
        )),
    };
}

async function fetchPageUserScripts(url) {
    const none = { scripts: [], siteDisabled: false };
    if (!url) return none;
    try {
        const response = await sendNativeMessage({
            action: 'getPageUserScripts',
            url,
        });
        return normalizePageUserScripts(response);
    } catch (error) {
        console.warn('[SafeGuard] Failed to fetch page userscripts:', error);
        return none;
    }
}

async function setUserscriptSiteDisabled(scriptId, disabled) {
    if (!scriptId || !host) {
        return { ok: false, error: 'Invalid userscript site setting request' };
    }
    try {
        const response = await sendNativeMessage({
            action: 'setUserScriptSiteDisabledState',
            scriptId,
            host,
            disabled: Boolean(disabled),
        }, 5000);
        return response || { ok: false, error: 'Userscript setting returned no response' };
    } catch (error) {
        return { ok: false, error: error && error.message ? error.message : String(error) };
    }
}

function renderPageUserScripts(scripts, controlsDisabled = false) {
    const section = document.getElementById('userscripts-section');
    const list = document.getElementById('userscripts-list');
    const empty = document.getElementById('userscripts-empty');
    const count = document.getElementById('userscripts-count');
    if (!section || !list) return;

    const normalizedScripts = Array.isArray(scripts) ? scripts : [];
    currentPageUserScripts = normalizedScripts;
    if (count) count.textContent = String(normalizedScripts.filter((script) => script && script.running !== false).length);

    if (normalizedScripts.length === 0) {
        replaceChildrenPreservingScroll(list, []);
        section.hidden = true;
        setUserscriptsExpanded(false);
        return;
    }

    section.hidden = false;
    if (empty) empty.hidden = true;
    const siteToggle = document.getElementById('userscripts-site-toggle');
    if (siteToggle) {
        siteToggle.checked = !userScriptsSiteDisabled;
        siteToggle.disabled = controlsDisabled;
    }

    const nextNodes = [];
    for (const script of normalizedScripts) {
        const idSuffix = String(script.id).replace(/[^A-Za-z0-9_-]/g, '_');
        const toggleId = `userscript-toggle-${idSuffix}`;
        const nameId = `userscript-name-${idSuffix}`;

        const row = document.createElement('div');
        row.className = 'userscript-row';

        const text = document.createElement('span');
        text.className = 'userscript-text';

        const name = document.createElement('span');
        name.className = 'userscript-name';
        name.id = nameId;
        name.textContent = script.name;
        text.appendChild(name);

        const control = document.createElement('label');
        control.className = 'switch';
        control.htmlFor = toggleId;

        const input = document.createElement('input');
        input.type = 'checkbox';
        input.id = toggleId;
        input.className = 'userscript-toggle';
        input.setAttribute('data-script-id', script.id);
        input.setAttribute('aria-labelledby', nameId);
        input.setAttribute('aria-label', script.name);
        input.checked = !script.disabledForSite;
        // The site switch already stops every script; the per-script rows
        // show their own state but cannot be flipped until it is back on.
        input.disabled = controlsDisabled || userScriptsSiteDisabled;

        const slider = document.createElement('span');
        slider.className = 'slider';
        slider.setAttribute('aria-hidden', 'true');

        control.appendChild(input);
        control.appendChild(slider);
        row.appendChild(text);
        row.appendChild(control);
        nextNodes.push(row);
    }

    replaceChildrenPreservingScroll(list, nextNodes);
    setUserscriptsExpanded(userscriptsExpanded);
}

async function invokeUserscriptCommand(tabId, frameId, bridgeId, commandId) {
    if (!tabId || !bridgeId || !commandId) {
        return { ok: false, error: 'Invalid menu command request' };
    }
    try {
        const response = await browser.runtime.sendMessage({
            action: 'safeguard:menu:invokeCommand',
            tabId,
            frameId,
            bridgeId,
            commandId,
        });
        return response || { ok: false, error: 'Menu command invocation returned no response' };
    } catch (error) {
        return { ok: false, error: error && error.message ? error.message : String(error) };
    }
}


function noAutoplayAllowKey(siteHost) {
    return `${NO_AUTOPLAY_ALLOW_PREFIX}${siteHost}`;
}

function isNativeNoAutoplayState(response) {
    return Boolean(
        response
        && typeof response.enabled === 'boolean'
        && typeof response.siteAllowed === 'boolean'
        && typeof response.globalEnabled === 'boolean'
    );
}

async function readNoAutoplayLocalCache(siteHost) {
    const keys = [NO_AUTOPLAY_ENABLED_KEY];
    if (siteHost) keys.push(noAutoplayAllowKey(siteHost));
    try {
        const result = await browser.storage.local.get(keys);
        return {
            enabled: result[NO_AUTOPLAY_ENABLED_KEY] === true,
            siteAllowed: siteHost ? result[noAutoplayAllowKey(siteHost)] === true : false,
        };
    } catch (error) {
        console.warn('[SafeGuard] Failed to read No Autoplay local cache:', error);
        return null;
    }
}

async function mirrorNoAutoplayLocalCache(enabled, siteHost, siteAllowed) {
    try {
        await browser.storage.local.set({ [NO_AUTOPLAY_ENABLED_KEY]: enabled === true });
        if (siteHost) {
            const allowKey = noAutoplayAllowKey(siteHost);
            if (siteAllowed === true) {
                await browser.storage.local.set({ [allowKey]: true });
            } else {
                await browser.storage.local.remove(allowKey);
            }
        }
    } catch (error) {
        console.warn('[SafeGuard] Failed to mirror No Autoplay cache:', error);
    }
}

function normalizeNativeNoAutoplayState(response) {
    if (!isNativeNoAutoplayState(response)) return null;
    return {
        enabled: response.enabled,
        siteAllowed: response.siteAllowed,
        globalEnabled: response.globalEnabled,
        overrideState: typeof response.overrideState === 'string' ? response.overrideState : 'none',
    };
}

async function fetchNativeNoAutoplayState(siteHost) {
    try {
        const message = { action: 'getNoAutoplayState' };
        if (siteHost) message.host = siteHost;
        const response = await sendNativeMessage(message);
        return normalizeNativeNoAutoplayState(response);
    } catch (error) {
        console.warn('[SafeGuard] Failed to read native No Autoplay state:', error);
        return null;
    }
}

async function hasMigratedNoAutoplayToNative() {
    try {
        const result = await browser.storage.local.get(NO_AUTOPLAY_NATIVE_MIGRATED_KEY);
        return result[NO_AUTOPLAY_NATIVE_MIGRATED_KEY] === true;
    } catch {
        return false;
    }
}

async function markNoAutoplayNativeMigrated() {
    try {
        await browser.storage.local.set({ [NO_AUTOPLAY_NATIVE_MIGRATED_KEY]: true });
    } catch (error) {
        console.warn('[SafeGuard] Failed to persist No Autoplay native migration flag:', error);
    }
}

function normalizedLegacyNoAutoplayAllowHost(rawHost) {
    let host = String(rawHost || '').trim().toLowerCase();
    if (!host) return null;
    const schemeIndex = host.indexOf('://');
    if (schemeIndex !== -1) host = host.slice(schemeIndex + 3);
    const separatorIndex = host.search(/[/?#]/);
    if (separatorIndex !== -1) host = host.slice(0, separatorIndex);
    const credentialsIndex = host.lastIndexOf('@');
    if (credentialsIndex !== -1) host = host.slice(credentialsIndex + 1);
    const portIndex = host.indexOf(':');
    if (portIndex !== -1) host = host.slice(0, portIndex);
    return /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}$/.test(host) ? host : null;
}

async function collectLegacyNoAutoplayAllowHosts(siteHost, localSiteAllowed) {
    const hosts = new Set();
    const addHost = (candidate) => {
        const host = normalizedLegacyNoAutoplayAllowHost(candidate);
        if (host) hosts.add(host);
    };
    if (localSiteAllowed === true) addHost(siteHost);
    let all;
    try {
        all = await browser.storage.local.get(null);
    } catch (error) {
        console.warn('[SafeGuard] Failed to enumerate legacy No Autoplay allows:', error);
        throw error;
    }
    for (const [key, value] of Object.entries(all || {})) {
        if (!key.startsWith(NO_AUTOPLAY_ALLOW_PREFIX) || value !== true) continue;
        addHost(key.slice(NO_AUTOPLAY_ALLOW_PREFIX.length));
    }
    return [...hosts];
}

async function migrateLegacyNoAutoplayToNative(local, siteHost) {
    if (await hasMigratedNoAutoplayToNative()) {
        return { ok: true, wrote: false };
    }
    let wrote = false;
    try {
        const hosts = await collectLegacyNoAutoplayAllowHosts(siteHost, local.siteAllowed);
        for (const host of hosts) {
            const siteResponse = await sendNativeMessage({
                action: 'setNoAutoplaySiteAllowed',
                host,
                allowed: true,
            });
            if (siteResponse && siteResponse.error === 'Invalid host') {
                continue;
            }
            if (!siteResponse || siteResponse.ok !== true
                || typeof siteResponse.enabled !== 'boolean'
                || typeof siteResponse.siteAllowed !== 'boolean') {
                return { ok: false, wrote };
            }
            wrote = true;
        }
        if (local.enabled === true) {
            const enabledResponse = await sendNativeMessage({
                action: 'setNoAutoplayEnabled',
                enabled: true,
            });
            if (!enabledResponse || enabledResponse.ok !== true || typeof enabledResponse.enabled !== 'boolean') {
                return { ok: false, wrote };
            }
            wrote = true;
        }
        await markNoAutoplayNativeMigrated();
        return { ok: true, wrote };
    } catch (error) {
        console.warn('[SafeGuard] Failed to migrate No Autoplay state to native:', error);
        return { ok: false, wrote };
    }
}

async function getNoAutoplayState(siteHost, preloadedNative = undefined) {
    const local = await readNoAutoplayLocalCache(siteHost);
    const localForMigrate = local ?? { enabled: false, siteAllowed: false };
    let native = preloadedNative !== undefined
        ? normalizeNativeNoAutoplayState(preloadedNative)
        : await fetchNativeNoAutoplayState(siteHost);
    if (!native) {
        return local ?? { enabled: false, siteAllowed: false };
    }

    const migration = await migrateLegacyNoAutoplayToNative(localForMigrate, siteHost);
    if (!migration.ok) {
        if (local !== null) {
            return local;
        }
        return native;
    }

    if (migration.wrote) {
        native = await fetchNativeNoAutoplayState(siteHost) || native;
    }
    await mirrorNoAutoplayLocalCache(native.globalEnabled, siteHost, native.siteAllowed);
    return native;
}

async function setNoAutoplayEnabled(enabled) {
    const nextEnabled = enabled === true;
    const response = await sendNativeMessage({
        action: 'setNoAutoplayEnabled',
        enabled: nextEnabled,
    });
    if (!response || response.ok !== true || typeof response.enabled !== 'boolean') {
        throw new Error('Native No Autoplay enabled write did not persist');
    }
    await mirrorNoAutoplayLocalCache(response.enabled, null, false);
}

async function setNoAutoplaySiteAllowed(siteHost, allowed, options = {}) {
    if (!siteHost) return;
    const nextAllowed = allowed === true;
    const message = {
        action: 'setNoAutoplaySiteAllowed',
        host: siteHost,
        allowed: nextAllowed,
    };
    if (options.reset === true) message.reset = true;
    const response = await sendNativeMessage(message);
    if (response?.ok !== true || !isNativeNoAutoplayState(response)) {
        throw new Error('Native No Autoplay site allow write did not persist');
    }
    await mirrorNoAutoplayLocalCache(response.globalEnabled, siteHost, response.siteAllowed);
    return response;
}

function renderOverrideMeta(metaEl, textEl, resetEl, overrideState, globalOn, locked) {
    if (!metaEl || !textEl) return;
    textEl.classList.remove('is-included');
    if (overrideState === 'included') {
        textEl.textContent = t('popup_override_on_site', undefined, 'On for this site only');
        textEl.classList.add('is-included');
        metaEl.hidden = false;
        if (resetEl) { resetEl.hidden = false; resetEl.disabled = Boolean(locked); }
    } else if (overrideState === 'excluded') {
        textEl.textContent = t('popup_override_off_site', undefined, 'Off on this site');
        metaEl.hidden = false;
        if (resetEl) { resetEl.hidden = false; resetEl.disabled = Boolean(locked); }
    } else if (overrideState === 'dormant') {
        textEl.textContent = t('popup_override_saved', undefined, 'Site choice saved');
        metaEl.hidden = false;
        if (resetEl) { resetEl.hidden = false; resetEl.disabled = Boolean(locked); }
    } else if (!globalOn) {
        textEl.textContent = t('popup_override_off_globally', undefined, 'Off in Settings');
        metaEl.hidden = false;
        if (resetEl) resetEl.hidden = true;
    } else {
        metaEl.hidden = true;
        if (resetEl) resetEl.hidden = true;
    }
}

// The global and per-site switches both read as Block Autoplay (off by default,
// matching `state.enabled` = gate armed). The site switch overrides the global
// default in either direction (#835, #1241).
function updateNoAutoplayControls(state, options = {}) {
    lastNoAutoplayState = state || { enabled: false, siteAllowed: false, globalEnabled: false, overrideState: 'none' };
    const siteRow = document.getElementById('no-autoplay-site-row');
    const siteToggle = document.getElementById('no-autoplay-site-toggle');
    const locked = options.locked === true;
    if (siteRow) siteRow.hidden = !options.host;
    if (siteToggle) {
        siteToggle.checked = Boolean(lastNoAutoplayState.enabled);
        siteToggle.disabled = locked || options.siteDisabled === true;
    }
    const globalBlockAutoplay = lastNoAutoplayState.globalEnabled === true;
    renderOverrideMeta(
        document.getElementById('autoplay-override-meta'),
        document.getElementById('autoplay-override-text'),
        document.getElementById('autoplay-override-reset'),
        options.host ? (lastNoAutoplayState.overrideState || 'none') : 'none',
        globalBlockAutoplay,
        locked || options.siteDisabled === true
    );
}

function updateCosmeticControls(state, options = {}) {
    lastCosmeticState = state || { enabled: null, globalEnabled: true, overrideState: 'none' };
    const row = document.getElementById('cosmetic-site-row');
    const toggle = document.getElementById('cosmetic-site-toggle');
    const hasHost = Boolean(options.host);
    if (row) row.hidden = !hasHost;
    const globalEnabled = lastCosmeticState.globalEnabled !== false;
    const enabled = typeof lastCosmeticState.enabled === 'boolean' ? lastCosmeticState.enabled : null;
    const disabled = options.locked === true || options.siteDisabled === true || enabled === null;
    if (toggle) {
        toggle.checked = enabled === true;
        toggle.disabled = disabled;
    }
    renderOverrideMeta(
        document.getElementById('cosmetic-override-meta'),
        document.getElementById('cosmetic-override-text'),
        document.getElementById('cosmetic-override-reset'),
        hasHost ? (lastCosmeticState.overrideState || 'none') : 'none',
        globalEnabled,
        disabled
    );
}

function updateSiteOverridesFooter(targetHost, siteState, zapperState) {
    const footer = document.getElementById('site-overrides-footer');
    const summary = document.getElementById('site-overrides-summary');
    if (!footer || !summary) return;
    if (!targetHost) {
        footer.hidden = true;
        return;
    }
    let count = 0;
    if (siteState && (siteState.whitelisted || siteState.disabled)) count += 1;
    count += currentSiteFilterLists.lists.filter((l) => l.overridden).length;
    if (lastCosmeticState && lastCosmeticState.overrideState && lastCosmeticState.overrideState !== 'none') count += 1;
    if (userScriptsSiteDisabled) count += 1;
    count += currentPageUserScripts.filter((s) => s.disabledForSite).length;
    if (zapperState && zapperState.disabled) count += 1;
    count += Array.isArray(currentZapperRules) ? currentZapperRules.length : 0;
    if (lastNoAutoplayState && lastNoAutoplayState.overrideState && lastNoAutoplayState.overrideState !== 'none') count += 1;

    if (count === 0) {
        summary.textContent = t('popup_follows_settings', undefined, 'Follows Settings defaults');
    } else if (count === 1) {
        summary.textContent = t('popup_override_count_one', undefined, '1 override on this site');
    } else {
        summary.textContent = t('popup_override_count_other', [String(count)], `${count} overrides on this site`);
    }
    footer.hidden = false;
}

// The per-site switches act on `host`, so they stay locked until the
// current site's state is on screen.
function lockSiteControls() {
    for (const id of ['site-enabled-toggle', 'enable-toggle', 'userscripts-site-toggle', 'zapper-enabled-toggle', 'no-autoplay-site-toggle', 'cosmetic-site-toggle', 'zapper-activate', 'zapper-rules-toggle', 'zapper-clear']) {
        const control = document.getElementById(id);
        if (control) control.disabled = true;
    }
}

async function showYouTubeQuality(siteHost) {
    const section = document.getElementById('youtube-quality');
    if (!section) return;
    section.hidden = !/(^|\.)youtube\.com$/.test(siteHost);
    const more = document.getElementById('youtube-quality-more');
    if (more) more.hidden = section.hidden;
    if (section.hidden || section.dataset.ready) return;
    const keys = ['youtubeWifi', 'youtubeMobile'];
    const prefs = await browser.storage.local.get(keys);
    for (const key of keys) {
        const select = document.getElementById(key);
        select.replaceChildren(new Option(t('popup_youtube_auto', undefined, 'Auto'), '0'));
        for (const height of [2160, 1440, 1080, 720, 480, 360, 240, 144]) {
            select.add(new Option(`${height}p`, String(height)));
        }
        select.value = String(prefs[key] || 0);
        select.onchange = () => browser.storage.local.set({ [key]: Number(select.value) });
    }
    const captions = document.getElementById('captions-toggle');
    if (captions) {
        const stored = await browser.storage.local.get('safeguardCaptionsV1').catch(() => ({}));
        captions.checked = stored?.safeguardCaptionsV1?.enabled === true;
        captions.onchange = () => browser.storage.local.set({ safeguardCaptionsV1: { enabled: captions.checked } });
    }
    section.dataset.ready = 'true';
}

// Media: page speed and volume, and downloads. Downloads go through the
// native handler, which wakes Safe Guard in the background to run yt-dlp.
const MEDIA_RATE_STEP = 0.25;

function formatRate(rate) {
    const value = Math.round(Number(rate || 1) * 100) / 100;
    return `${Number.isInteger(value) ? value.toFixed(1) : value}×`;
}

// MARK: Tabs — find a tab, close duplicates or a site's tabs, sort, save and restore sessions.

const TAB_SESSIONS_KEY = 'safeguardTabSessionsV1';
const TAB_SESSIONS_LIMIT = 20;

function tabHost(tab) {
    try { return new URL(tab.url).hostname.replace(/^www\./, ''); } catch { return ''; }
}

function tabKey(tab) {
    // The same page with another fragment is the same page.
    try {
        const url = new URL(tab.url);
        url.hash = '';
        return url.href;
    } catch {
        return tab.url || '';
    }
}

async function setupTabsSection() {
    const section = document.getElementById('tabs-section');
    const status = document.getElementById('tabs-status');
    if (!section || !status || !browser.tabs?.query || !(await isMacPlatform())) return;
    section.hidden = false;
    const search = document.getElementById('tabs-search');
    const results = document.getElementById('tabs-results');
    const sessions = document.getElementById('tabs-sessions');
    const count = document.getElementById('tabs-count');
    const placeholder = t('popup_tabs_search', undefined, '');
    if (search && placeholder) search.placeholder = placeholder;
    const showStatus = (text) => {
        status.hidden = !text;
        status.textContent = text || '';
    };
    const active = await getActiveTab().catch(() => null);
    const windowTabs = async () => {
        const tabs = await browser.tabs.query({ currentWindow: true }).catch(() => []);
        return tabs.filter((tab) => typeof tab.id === 'number');
    };
    const allTabs = async () => (await browser.tabs.query({}).catch(() => [])).filter((tab) => typeof tab.id === 'number');
    const refreshCount = async () => {
        const tabs = await windowTabs();
        if (count) count.textContent = tabs.length ? String(tabs.length) : '';
    };
    const closeTabs = async (tabs) => {
        const ids = tabs.filter((tab) => !tab.pinned).map((tab) => tab.id);
        if (!ids.length) return 0;
        await browser.tabs.remove(ids);
        return ids.length;
    };
    const switchTo = async (tab) => {
        await browser.tabs.update(tab.id, { active: true }).catch(() => {});
        if (typeof tab.windowId === 'number' && browser.windows?.update) {
            await browser.windows.update(tab.windowId, { focused: true }).catch(() => {});
        }
        window.close();
    };

    const renderResults = async () => {
        const query = (search?.value || '').trim().toLowerCase();
        results.textContent = '';
        if (!query) {
            results.hidden = true;
            return;
        }
        const words = query.split(/\s+/);
        const matches = (await allTabs()).filter((tab) => {
            const haystack = `${tab.title || ''} ${tab.url || ''}`.toLowerCase();
            return words.every((word) => haystack.includes(word));
        }).slice(0, 8);
        for (const tab of matches) {
            const item = document.createElement('li');
            const button = document.createElement('button');
            button.type = 'button';
            button.className = 'tabs-result';
            const title = document.createElement('span');
            title.className = 'tabs-result-title';
            title.textContent = tab.title || tab.url || '';
            const host = document.createElement('span');
            host.className = 'tabs-result-host';
            host.textContent = tabHost(tab);
            button.append(title, host);
            button.addEventListener('click', () => { switchTo(tab); });
            item.append(button);
            results.append(item);
        }
        if (!matches.length) {
            const item = document.createElement('li');
            item.className = 'hint';
            item.textContent = t('popup_tabs_none', undefined, 'No tabs match.');
            results.append(item);
        }
        results.hidden = false;
    };
    search?.addEventListener('input', () => { renderResults(); });
    search?.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter') return;
        const first = results.querySelector('button.tabs-result');
        if (first) first.click();
    });

    document.getElementById('tabs-duplicates')?.addEventListener('click', async () => {
        const seen = new Set();
        const duplicates = [];
        // The active tab is kept over its copies.
        const tabs = (await windowTabs()).sort((a, b) => Number(b.id === active?.id) - Number(a.id === active?.id));
        for (const tab of tabs) {
            const key = tabKey(tab);
            if (!key) continue;
            if (seen.has(key)) duplicates.push(tab); else seen.add(key);
        }
        const closed = await closeTabs(duplicates).catch(() => 0);
        showStatus(closed
            ? t('popup_tabs_closed', [String(closed)], `Closed ${closed} tabs.`)
            : t('popup_tabs_no_duplicates', undefined, 'No duplicate tabs.'));
        refreshCount();
    });

    document.getElementById('tabs-site')?.addEventListener('click', async () => {
        const host = active ? tabHost(active) : '';
        if (!host) return;
        const closed = await closeTabs((await windowTabs()).filter((tab) => tabHost(tab) === host && tab.id !== active.id)).catch(() => 0);
        showStatus(closed
            ? t('popup_tabs_closed', [String(closed)], `Closed ${closed} tabs.`)
            : t('popup_tabs_no_site', [host], `No other tabs from ${host}.`));
        refreshCount();
    });

    document.getElementById('tabs-sort')?.addEventListener('click', async () => {
        const tabs = await windowTabs();
        const pinned = tabs.filter((tab) => tab.pinned).length;
        const sorted = tabs.filter((tab) => !tab.pinned).sort((a, b) =>
            tabHost(a).localeCompare(tabHost(b)) || a.index - b.index);
        try {
            for (let i = 0; i < sorted.length; i += 1) {
                await browser.tabs.move(sorted[i].id, { index: pinned + i });
            }
            showStatus(t('popup_tabs_sorted', undefined, 'Tabs sorted by site.'));
        } catch (error) {
            console.error('[SafeGuard] Sorting tabs failed:', error);
            showStatus(t('popup_tabs_sort_failed', undefined, 'Safari did not let the tabs move.'));
        }
    });

    const loadSessions = async () => {
        const stored = await browser.storage.local.get(TAB_SESSIONS_KEY).catch(() => ({}));
        return Array.isArray(stored?.[TAB_SESSIONS_KEY]) ? stored[TAB_SESSIONS_KEY] : [];
    };
    const saveSessions = (list) => browser.storage.local.set({ [TAB_SESSIONS_KEY]: list.slice(0, TAB_SESSIONS_LIMIT) });
    const renderSessions = async () => {
        const list = await loadSessions();
        sessions.textContent = '';
        sessions.hidden = list.length === 0;
        for (const session of list) {
            const item = document.createElement('li');
            item.className = 'tabs-session';
            const open = document.createElement('button');
            open.type = 'button';
            open.className = 'tabs-result';
            const title = document.createElement('span');
            title.className = 'tabs-result-title';
            title.textContent = new Date(session.savedAt).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
            const detail = document.createElement('span');
            detail.className = 'tabs-result-host';
            detail.textContent = t('popup_tabs_session_count', [String(session.urls.length)], `${session.urls.length} tabs`);
            open.append(title, detail);
            open.title = t('popup_tabs_restore', undefined, 'Open these tabs');
            open.addEventListener('click', async () => {
                if (browser.windows?.create) {
                    const made = await browser.windows.create({ url: session.urls }).then(() => true, () => false);
                    if (made) { window.close(); return; }
                }
                for (const url of session.urls) await browser.tabs.create({ url, active: false }).catch(() => {});
                window.close();
            });
            const remove = document.createElement('button');
            remove.type = 'button';
            remove.className = 'icon-button tabs-session-remove';
            remove.setAttribute('aria-label', t('popup_tabs_delete', undefined, 'Delete'));
            remove.textContent = '×';
            remove.addEventListener('click', async () => {
                await saveSessions((await loadSessions()).filter((entry) => entry.savedAt !== session.savedAt));
                renderSessions();
            });
            item.append(open, remove);
            sessions.append(item);
        }
    };
    document.getElementById('tabs-save')?.addEventListener('click', async () => {
        const urls = (await windowTabs()).map((tab) => tab.url).filter((url) => /^https?:/i.test(url || ''));
        if (!urls.length) return;
        await saveSessions([{ savedAt: Date.now(), urls }, ...(await loadSessions())]);
        showStatus(t('popup_tabs_saved', [String(urls.length)], `Saved ${urls.length} tabs.`));
        renderSessions();
    });

    const playingList = document.getElementById('tabs-playing');
    const playingLabel = document.getElementById('tabs-playing-label');
    const renderPlaying = async () => {
        const response = await browser.runtime.sendMessage({ action: 'safeguard:getPlayingTabs' }).catch(() => null);
        const ids = new Set(Array.isArray(response?.tabIds) ? response.tabIds : []);
        const tabs = ids.size ? (await allTabs()).filter((tab) => ids.has(tab.id)) : [];
        playingList.textContent = '';
        playingList.hidden = tabs.length === 0;
        playingLabel.hidden = tabs.length === 0;
        if (tabs.length) section.open = true;
        for (const tab of tabs) {
            const item = document.createElement('li');
            item.className = 'tabs-session';
            const open = document.createElement('button');
            open.type = 'button';
            open.className = 'tabs-result';
            const title = document.createElement('span');
            title.className = 'tabs-result-title';
            title.textContent = `♪ ${tab.title || tab.url || ''}`;
            const host = document.createElement('span');
            host.className = 'tabs-result-host';
            host.textContent = tabHost(tab);
            open.append(title, host);
            open.addEventListener('click', () => { switchTo(tab); });
            const pause = document.createElement('button');
            pause.type = 'button';
            pause.className = 'icon-button tabs-session-remove';
            pause.setAttribute('aria-label', t('popup_tabs_pause', undefined, 'Pause'));
            pause.textContent = '❚❚';
            pause.addEventListener('click', async () => {
                await browser.tabs.sendMessage(tab.id, { type: 'safeguard:media:pauseAll' }).catch(() => {});
                setTimeout(renderPlaying, 500);
            });
            item.append(open, pause);
            playingList.append(item);
        }
    };

    refreshCount();
    renderSessions();
    renderPlaying();
}

// MARK: Save — read-later list and the web clipper (Markdown, Notes, Obsidian).

const LATER_KEY = 'safeguardLaterV1';
const LATER_LIMIT = 300;

// Runs inside the page: the article (or the selection) as Markdown and as plain HTML.
function clipPageContent() {
    const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'NAV', 'ASIDE', 'FOOTER', 'FORM', 'BUTTON', 'SVG', 'IFRAME', 'DIALOG', 'INPUT', 'SELECT', 'TEXTAREA', 'CANVAS', 'VIDEO', 'AUDIO']);
    const KEEP_HTML = new Set(['H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'P', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'PRE', 'CODE', 'A', 'B', 'STRONG', 'I', 'EM', 'BR', 'HR', 'TABLE', 'THEAD', 'TBODY', 'TR', 'TD', 'TH', 'IMG']);
    const selection = window.getSelection();
    let root;
    if (selection && !selection.isCollapsed && String(selection).trim().length > 20) {
        root = document.createElement('div');
        for (let i = 0; i < selection.rangeCount; i += 1) root.appendChild(selection.getRangeAt(i).cloneContents());
    } else {
        root = document.querySelector('article') || document.querySelector('main, [role=main]');
        if (!root) {
            let best = document.body;
            let bestScore = 0;
            for (const el of document.querySelectorAll('div, section')) {
                let score = 0;
                for (const child of el.children) if (child.tagName === 'P') score += child.textContent.length;
                if (score > bestScore) { bestScore = score; best = el; }
            }
            root = best;
        }
    }
    const isHidden = (el) => {
        if (!el.isConnected) return false;
        const style = getComputedStyle(el);
        return style.display === 'none' || style.visibility === 'hidden';
    };
    const abs = (value) => { try { return new URL(value, location.href).href; } catch { return ''; } };
    const squash = (text) => text.replace(/\s+/g, ' ');

    const inline = (node) => {
        if (node.nodeType === Node.TEXT_NODE) return squash(node.textContent).replace(/([*_`\[\]])/g, '\\$1');
        if (node.nodeType !== Node.ELEMENT_NODE || SKIP.has(node.tagName) || isHidden(node)) return '';
        const inner = () => Array.from(node.childNodes).map(inline).join('');
        switch (node.tagName) {
            case 'BR': return '  \n';
            case 'A': {
                const text = inner().trim();
                const href = abs(node.getAttribute('href') || '');
                return text && /^https?:/.test(href) ? `[${text}](${href})` : text;
            }
            case 'STRONG': case 'B': { const text = inner().trim(); return text ? `**${text}**` : ''; }
            case 'EM': case 'I': { const text = inner().trim(); return text ? `*${text}*` : ''; }
            case 'CODE': return '`' + node.textContent.replace(/`/g, '\\`') + '`';
            case 'IMG': {
                const src = abs(node.currentSrc || node.getAttribute('src') || '');
                return /^https?:/.test(src) ? `![${squash(node.alt || '').trim()}](${src})` : '';
            }
            default: return inner();
        }
    };
    const BLOCKS = new Set(['P', 'DIV', 'SECTION', 'ARTICLE', 'MAIN', 'HEADER', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'PRE', 'TABLE', 'FIGURE', 'FIGCAPTION', 'HR', 'DL', 'DT', 'DD']);
    const blocks = (node, depth = 0) => {
        const out = [];
        let line = '';
        const flush = () => { if (line.trim()) out.push(line.trim()); line = ''; };
        for (const child of node.childNodes) {
            if (child.nodeType === Node.ELEMENT_NODE && (SKIP.has(child.tagName) || isHidden(child))) continue;
            if (child.nodeType !== Node.ELEMENT_NODE || !BLOCKS.has(child.tagName)) { line += inline(child); continue; }
            flush();
            const tag = child.tagName;
            if (/^H[1-6]$/.test(tag)) { const text = inline(child).trim(); if (text) out.push('#'.repeat(Number(tag[1])) + ' ' + text); }
            else if (tag === 'UL' || tag === 'OL') {
                // One block per list; a nested list is indented by its parent item.
                let n = 1;
                const lines = [];
                for (const item of child.children) {
                    if (item.tagName !== 'LI' || isHidden(item)) continue;
                    const marker = tag === 'OL' ? `${n++}. ` : '- ';
                    const body = blocks(item, depth + 1).join('\n').trim();
                    if (body) lines.push(marker + body.replace(/\n/g, '\n' + ' '.repeat(marker.length)));
                }
                if (lines.length) out.push(lines.join('\n'));
            }
            else if (tag === 'BLOCKQUOTE') { const body = blocks(child, depth).join('\n\n'); if (body) out.push(body.split('\n').map((l) => '> ' + l).join('\n')); }
            else if (tag === 'PRE') out.push('```\n' + child.textContent.replace(/\n$/, '') + '\n```');
            else if (tag === 'HR') out.push('---');
            else if (tag === 'TABLE') {
                const rows = Array.from(child.querySelectorAll('tr')).map((tr) => Array.from(tr.children).map((cell) => inline(cell).trim().replace(/\|/g, '\\|')));
                if (rows.length) {
                    const width = Math.max(...rows.map((r) => r.length));
                    const fmt = (r) => '| ' + Array.from({ length: width }, (_, i) => r[i] || '').join(' | ') + ' |';
                    out.push([fmt(rows[0]), '|' + ' --- |'.repeat(width), ...rows.slice(1).map(fmt)].join('\n'));
                }
            }
            else out.push(...blocks(child, depth));
        }
        flush();
        return out;
    };
    const markdown = blocks(root).join('\n\n').replace(/\n{3,}/g, '\n\n').trim();

    const escapeHTML = (text) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
    const VOID = new Set(['BR', 'HR', 'IMG']);
    const PLAIN_BLOCKS = new Set(['DIV', 'SECTION', 'FIGURE', 'FIGCAPTION', 'HEADER', 'ARTICLE', 'MAIN', 'DL', 'DT', 'DD']);
    const toHTML = (node) => {
        if (node.nodeType === Node.TEXT_NODE) return escapeHTML(node.textContent);
        if (node.nodeType !== Node.ELEMENT_NODE && node.nodeType !== Node.DOCUMENT_FRAGMENT_NODE) return '';
        const inner = () => Array.from(node.childNodes).map(toHTML).join('');
        if (node.nodeType === Node.DOCUMENT_FRAGMENT_NODE) return inner();
        if (SKIP.has(node.tagName) || isHidden(node)) return '';
        const tag = node.tagName;
        if (!KEEP_HTML.has(tag)) return PLAIN_BLOCKS.has(tag) ? `<div>${inner()}</div>` : inner();
        let attrs = '';
        if (tag === 'A') { const href = abs(node.getAttribute('href') || ''); if (/^https?:/.test(href)) attrs = ` href="${escapeHTML(href)}"`; }
        if (tag === 'IMG') {
            const src = abs(node.currentSrc || node.getAttribute('src') || '');
            if (!/^https?:/.test(src)) return '';
            attrs = ` src="${escapeHTML(src)}" alt="${escapeHTML(node.alt || '')}"`;
        }
        const name = tag.toLowerCase();
        return VOID.has(tag) ? `<${name}${attrs}>` : `<${name}${attrs}>${inner()}</${name}>`;
    };
    return { title: document.title || location.href, url: location.href, markdown, html: toHTML(root) };
}

async function setupSaveSection() {
    const section = document.getElementById('save-section');
    const status = document.getElementById('save-status');
    if (!section || !status || !(await isMacPlatform())) return;
    section.hidden = false;
    const tab = await getActiveTab().catch(() => null);
    const pageUsable = hasUsableHttpUrl(tab) && hasTabId(tab);
    const list = document.getElementById('later-list');
    const count = document.getElementById('later-count');
    const showStatus = (text) => {
        status.hidden = !text;
        status.textContent = text || '';
    };
    for (const id of ['later-add', 'clip-markdown', 'clip-notes', 'clip-obsidian']) {
        const button = document.getElementById(id);
        if (button && !pageUsable) button.disabled = true;
    }

    const loadLater = async () => {
        const stored = await browser.storage.local.get(LATER_KEY).catch(() => ({}));
        return Array.isArray(stored?.[LATER_KEY]) ? stored[LATER_KEY] : [];
    };
    const saveLater = (items) => browser.storage.local.set({ [LATER_KEY]: items.slice(0, LATER_LIMIT) });
    const renderLater = async () => {
        const items = await loadLater();
        count.textContent = items.length ? String(items.length) : '';
        list.textContent = '';
        list.hidden = items.length === 0;
        for (const entry of items.slice(0, 12)) {
            const item = document.createElement('li');
            item.className = 'tabs-session';
            const open = document.createElement('button');
            open.type = 'button';
            open.className = 'tabs-result';
            const title = document.createElement('span');
            title.className = 'tabs-result-title';
            title.textContent = entry.title || entry.url;
            const host = document.createElement('span');
            host.className = 'tabs-result-host';
            try { host.textContent = new URL(entry.url).hostname.replace(/^www\./, ''); } catch { host.textContent = ''; }
            open.append(title, host);
            open.title = entry.url;
            open.addEventListener('click', async () => {
                // Read means done: the page leaves the list as it opens.
                await saveLater((await loadLater()).filter((other) => other.url !== entry.url));
                await browser.tabs.create({ url: entry.url }).catch(() => {});
                window.close();
            });
            const remove = document.createElement('button');
            remove.type = 'button';
            remove.className = 'icon-button tabs-session-remove';
            remove.setAttribute('aria-label', t('popup_tabs_delete', undefined, 'Delete'));
            remove.textContent = '×';
            remove.addEventListener('click', async () => {
                await saveLater((await loadLater()).filter((other) => other.url !== entry.url));
                renderLater();
            });
            item.append(open, remove);
            list.append(item);
        }
        if (items.length > 12) {
            const more = document.createElement('li');
            more.className = 'hint';
            more.textContent = t('popup_later_more', [String(items.length - 12)], `And ${items.length - 12} more`);
            list.append(more);
        }
    };

    document.getElementById('later-add')?.addEventListener('click', async () => {
        const items = (await loadLater()).filter((entry) => entry.url !== tab.url);
        items.unshift({ url: tab.url, title: tab.title || tab.url, savedAt: Date.now() });
        await saveLater(items);
        showStatus(t('popup_later_added', undefined, 'Saved to read later.'));
        renderLater();
    });

    const clip = async () => {
        try {
            const [result] = await browser.scripting.executeScript({ target: { tabId: tab.id }, func: clipPageContent });
            const value = result?.result;
            if (!value || !value.markdown) throw new Error('empty');
            return value;
        } catch (error) {
            console.error('[SafeGuard] Clipping failed:', error);
            showStatus(t('popup_clip_failed', undefined, 'Safe Guard could not read this page.'));
            return null;
        }
    };
    const copy = async (text) => {
        try { await navigator.clipboard.writeText(text); return true; } catch { return false; }
    };
    document.getElementById('clip-markdown')?.addEventListener('click', async () => {
        const page = await clip();
        if (!page) return;
        const text = `# ${page.title}\n\n${page.url}\n\n${page.markdown}\n`;
        showStatus(await copy(text)
            ? t('popup_clip_copied', undefined, 'Markdown copied.')
            : t('popup_clip_failed', undefined, 'Safe Guard could not read this page.'));
    });
    const sendClip = async (action) => {
        const page = await clip();
        if (!page) return;
        showStatus(t('popup_clip_sending', undefined, 'Saving…'));
        const response = await sendNativeMessage({ action, title: page.title, url: page.url, markdown: page.markdown, html: page.html })
            .catch((error) => ({ ok: false, error: String(error) }));
        showStatus(response?.ok
            ? t(action === 'clipToNotes' ? 'popup_clip_notes_done' : 'popup_clip_obsidian_done', undefined, 'Saved.')
            : (response?.error || t('popup_clip_failed', undefined, 'Safe Guard could not read this page.')));
    };
    document.getElementById('clip-notes')?.addEventListener('click', () => { sendClip('clipToNotes'); });
    document.getElementById('clip-obsidian')?.addEventListener('click', () => { sendClip('clipToObsidian'); });
    renderLater();
}

// MARK: Page — per-site look (site-style.js applies it) and one-off page tools.

const SITE_STYLE_KEY = 'safeguardSiteStyleV1';
const PAGE_ZOOM_STEPS = [0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

function togglePageEditing() {
    const on = document.designMode !== 'on';
    document.designMode = on ? 'on' : 'off';
    return on;
}

function allowPageCopying() {
    if (!window.__safeguardCopyAllowed) {
        window.__safeguardCopyAllowed = true;
        for (const type of ['copy', 'cut', 'paste', 'contextmenu', 'selectstart', 'dragstart', 'beforecopy']) {
            window.addEventListener(type, (event) => event.stopImmediatePropagation(), true);
        }
        const style = document.createElement('style');
        style.textContent = '*, *::before, *::after { -webkit-user-select: text !important; user-select: text !important; }';
        (document.head || document.documentElement).appendChild(style);
    }
    for (const node of [document, document.body, document.documentElement]) {
        if (!node) continue;
        for (const name of ['oncopy', 'oncut', 'onpaste', 'oncontextmenu', 'onselectstart', 'ondragstart']) node[name] = null;
    }
    return true;
}

async function setupPageSection() {
    const section = document.getElementById('page-section');
    const status = document.getElementById('page-status');
    if (!section || !status || !(await isMacPlatform())) return;
    const tab = await getActiveTab().catch(() => null);
    let host = '';
    try {
        const url = new URL(tab?.url || '');
        if (url.protocol === 'http:' || url.protocol === 'https:') host = url.hostname.replace(/^www\./, '');
    } catch {}
    if (!host || typeof tab?.id !== 'number') return;
    section.hidden = false;
    document.getElementById('page-host').textContent = host;
    const dark = document.getElementById('page-dark');
    const font = document.getElementById('page-font');
    const zoomValue = document.getElementById('page-zoom-reset');
    const showStatus = (text) => {
        status.hidden = !text;
        status.textContent = text || '';
    };

    const loadAll = async () => {
        const stored = await browser.storage.local.get(SITE_STYLE_KEY).catch(() => ({}));
        const all = stored?.[SITE_STYLE_KEY];
        return all && typeof all === 'object' ? all : {};
    };
    let style = (await loadAll())[host] || {};
    const render = () => {
        dark.checked = style.dark === true;
        font.checked = style.font === true;
        zoomValue.textContent = `${Math.round((Number(style.zoom) || 1) * 100)}%`;
        if (style.dark || style.font || (style.zoom && style.zoom !== 1)) section.open = true;
    };
    const save = async (changes) => {
        style = { ...style, ...changes };
        const all = await loadAll();
        const keep = style.dark || style.font || (style.zoom && style.zoom !== 1);
        if (keep) all[host] = style; else delete all[host];
        await browser.storage.local.set({ [SITE_STYLE_KEY]: all });
        render();
    };
    dark.addEventListener('change', () => { save({ dark: dark.checked }); });
    font.addEventListener('change', () => { save({ font: font.checked }); });
    const stepZoom = (direction) => {
        const currentZoom = Number(style.zoom) || 1;
        let index = PAGE_ZOOM_STEPS.findIndex((step) => step >= currentZoom - 0.001);
        if (index < 0) index = PAGE_ZOOM_STEPS.length - 1;
        if (direction > 0 && PAGE_ZOOM_STEPS[index] <= currentZoom + 0.001) index += 1;
        if (direction < 0) index -= 1;
        index = Math.min(Math.max(index, 0), PAGE_ZOOM_STEPS.length - 1);
        save({ zoom: PAGE_ZOOM_STEPS[index] });
    };
    document.getElementById('page-zoom-in').addEventListener('click', () => stepZoom(1));
    document.getElementById('page-zoom-out').addEventListener('click', () => stepZoom(-1));
    zoomValue.addEventListener('click', () => { save({ zoom: 1 }); });

    const runInPage = async (func) => {
        try {
            const [result] = await browser.scripting.executeScript({ target: { tabId: tab.id }, func });
            return result?.result;
        } catch (error) {
            console.error('[SafeGuard] Page tool failed:', error);
            showStatus(t('popup_page_failed', undefined, 'Safe Guard cannot change this page.'));
            return undefined;
        }
    };
    document.getElementById('page-edit').addEventListener('click', async () => {
        const on = await runInPage(togglePageEditing);
        if (on === true) showStatus(t('popup_page_edit_on', undefined, 'You can now edit text on the page. Press the button again to stop.'));
        else if (on === false) showStatus(t('popup_page_edit_off', undefined, 'Editing is off.'));
    });
    document.getElementById('page-unlock').addEventListener('click', async () => {
        if (await runInPage(allowPageCopying)) showStatus(t('popup_page_unlocked', undefined, 'Selecting, copying and the context menu work again.'));
    });
    render();
}

// MARK: Focus — hold back distracting sites for a while (background.js does the holding).

const FOCUS_SETTINGS_KEY = 'safeguardFocusV1';
const FOCUS_DEFAULT_SITES = ['youtube.com', 'x.com', 'twitter.com', 'reddit.com', 'facebook.com', 'instagram.com', 'tiktok.com', 'vk.com'];

async function setupFocusSection() {
    const section = document.getElementById('focus-section');
    const sitesField = document.getElementById('focus-sites');
    if (!section || !sitesField || !(await isMacPlatform())) return;
    section.hidden = false;
    const start = document.getElementById('focus-start');
    const running = document.getElementById('focus-running');
    const remaining = document.getElementById('focus-remaining');
    const load = async () => {
        const stored = await browser.storage.local.get(FOCUS_SETTINGS_KEY).catch(() => ({}));
        const value = stored?.[FOCUS_SETTINGS_KEY] || {};
        return { until: Number(value.until) || 0, sites: Array.isArray(value.sites) ? value.sites : FOCUS_DEFAULT_SITES };
    };
    const readSites = () => sitesField.value.split(/[\s,]+/).map((site) => site.trim()).filter(Boolean);
    const save = (state) => browser.storage.local.set({ [FOCUS_SETTINGS_KEY]: state });
    let state = await load();
    sitesField.value = state.sites.join('\n');
    const render = () => {
        const active = state.until > Date.now();
        start.hidden = active;
        running.hidden = !active;
        if (!active) {
            remaining.textContent = '';
            return;
        }
        const time = new Date(state.until).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
        remaining.textContent = t('popup_focus_until', [time], `until ${time}`);
        section.open = true;
    };
    for (const button of start.querySelectorAll('button[data-minutes]')) {
        button.addEventListener('click', async () => {
            state = { sites: readSites(), until: Date.now() + Number(button.dataset.minutes) * 60000 };
            await save(state);
            render();
        });
    }
    document.getElementById('focus-stop')?.addEventListener('click', async () => {
        state = { ...state, until: 0 };
        await save(state);
        render();
    });
    sitesField.addEventListener('change', async () => {
        state = { ...state, sites: readSites() };
        await save(state);
    });
    render();
}

// MARK: Keyboard — on/off for the page shortcuts in keyboard.js, and the list of them.

const KEYBOARD_SETTINGS_KEY = 'safeguardKeyboardV1';
const LINK_CLEANER_SETTINGS_KEY = 'safeguardLinkCleanerV1';

async function setupKeyboardSection() {
    const section = document.getElementById('keyboard-section');
    const toggle = document.getElementById('keyboard-toggle');
    if (!section || !toggle || !(await isMacPlatform())) return;
    section.hidden = false;
    const stored = await browser.storage.local.get(KEYBOARD_SETTINGS_KEY).catch(() => ({}));
    toggle.checked = stored?.[KEYBOARD_SETTINGS_KEY]?.enabled !== false;
    toggle.addEventListener('change', () => {
        browser.storage.local.set({ [KEYBOARD_SETTINGS_KEY]: { enabled: toggle.checked } }).catch(() => {});
    });
    const cleaner = document.getElementById('link-cleaner-toggle');
    if (cleaner) {
        const cleanerStored = await browser.storage.local.get(LINK_CLEANER_SETTINGS_KEY).catch(() => ({}));
        cleaner.checked = cleanerStored?.[LINK_CLEANER_SETTINGS_KEY]?.enabled !== false;
        cleaner.addEventListener('change', () => {
            browser.storage.local.set({ [LINK_CLEANER_SETTINGS_KEY]: { enabled: cleaner.checked } }).catch(() => {});
        });
    }
}

async function setupMediaSection() {
    const section = document.getElementById('media-section');
    const status = document.getElementById('media-status');
    if (!section || !status || !(await isMacPlatform())) return;
    const tab = await getActiveTab().catch(() => null);
    const isWebPage = hasUsableHttpUrl(tab);
    const parts = { music: false, page: false, web: isWebPage };
    const refreshVisibility = () => {
        section.hidden = !(parts.music || parts.page || parts.web);
    };
    const showStatus = (text) => {
        status.hidden = !text;
        status.textContent = text || '';
    };

    // Download shows only where there is something to download: a known
    // video site, or a page playing audio or video.
    const direct = isWebPage && await setupDirectMedia(tab);
    parts.web = isWebPage && (direct || isVideoPageURL(tab.url) || await pageHasMedia(tab));
    if (parts.web) {
        setupMediaDownloads(tab, showStatus);
    }
    refreshVisibility();
}

// Runs in the tab's isolated world. Keep signed URLs in the tab and let
// WebKit handle the transfer, even after the popup has closed.
function directMediaInPage(page, selected) {
    if (location.href !== page || !/^https?:$/.test(location.protocol)) return { files: [] };
    const files = [];
    const urls = new Set();
    let stream = false, remote = false;
    for (const player of document.querySelectorAll('video,audio')) {
        if (player.mediaKeys || player.srcObject || player.controlsList?.contains('nodownload')) {
            stream = true;
            continue;
        }
        const source = player.currentSrc || player.getAttribute('src') || player.querySelector('source[src]')?.getAttribute('src');
        if (!source) continue;
        let url;
        try { url = new URL(source, document.baseURI); } catch { continue; }
        if (!/^https?:$/.test(url.protocol) || /\.(m3u8?|mpd|ism|m4s|ts)$/i.test(url.pathname)) {
            stream = true;
            continue;
        }
        if (url.username || url.password || urls.has(url.href)) continue;
        if (url.origin !== location.origin) { remote = true; continue; }
        const extension = url.pathname.match(/\.(mp4|m4v|mov|webm|ogv|mp3|m4a|aac|ogg|oga|opus|wav|flac)$/i)?.[1];
        if (!extension) continue;
        urls.add(url.href);
        const name = url.pathname.split('/').pop();
        const index = files.length;
        if (selected && selected.index === index && selected.name === name) {
            const link = document.createElement('a');
            link.href = url.href;
            link.download = '';
            link.click();
            return { requested: true };
        }
        files.push({ index, name, format: extension.toUpperCase() });
        if (files.length === 30) break;
    }
    return { files, stream, remote };
}

async function setupDirectMedia(tab) {
    const row = document.getElementById('media-direct');
    const select = document.getElementById('media-direct-source');
    const save = document.getElementById('media-direct-save');
    const hint = document.getElementById('media-direct-status');
    if (!row || !select || !save || !hint || !browser.scripting?.executeScript) return false;
    row.hidden = hint.hidden = true;
    const run = async selection => {
        const [response] = await browser.scripting.executeScript({
            target: { tabId: tab.id }, func: directMediaInPage, args: [tab.url, selection],
        });
        return response?.result;
    };
    const result = await run(null).catch(() => null);
    if (!result?.files?.length) {
        if (result?.stream || result?.remote) {
            hint.textContent = result.stream
                ? t('popup_direct_stream', undefined, 'This player has no downloadable original file.')
                : t('popup_direct_remote', undefined, 'Safari cannot save the original directly from another origin.');
            hint.hidden = false;
            return true;
        }
        return false;
    }
    select.setAttribute('aria-label', t('popup_direct_file', undefined, 'Media file'));
    select.replaceChildren(...result.files.map(file => {
        const option = document.createElement('option');
        option.textContent = result.files.length === 1 ? file.format : `${file.index + 1} · ${file.name}`;
        option.title = file.name;
        option.value = String(file.index);
        return option;
    }));
    save.onclick = async () => {
        save.disabled = true;
        const file = result.files[Number(select.value)];
        const reply = file && await run(file).catch(() => null);
        hint.textContent = reply?.requested
            ? t('popup_direct_sent', undefined, 'Request sent. Check Downloads in Safari.')
            : t('popup_direct_changed', undefined, 'File unavailable. Reopen the popup to refresh.');
        hint.hidden = false;
        save.disabled = false;
    };
    row.hidden = false;
    return true;
}

const VIDEO_PAGE_PATTERNS = [
    /^https?:\/\/(www\.|m\.|music\.)?youtube\.com\/(watch|shorts\/|live\/)/i,
    /^https?:\/\/youtu\.be\//i,
    /^https?:\/\/(www\.)?vimeo\.com\/\d+/i,
    /^https?:\/\/(www\.)?rutube\.ru\/(video|shorts)\//i,
    /^https?:\/\/(www\.)?(vk\.com|vkvideo\.ru)\/(video|clip)/i,
    /^https?:\/\/(www\.)?(x|twitter)\.com\/[^/]+\/status\/\d+/i,
    /^https?:\/\/(www\.)?tiktok\.com\/@[^/]+\/video\//i,
    /^https?:\/\/(www\.)?instagram\.com\/(reel|reels|p)\//i,
    /^https?:\/\/(www\.)?soundcloud\.com\/[^/]+\/[^/]+/i,
    /^https?:\/\/(www\.)?twitch\.tv\/(videos\/|[^/]+\/clip\/)/i,
    /^https?:\/\/(www\.)?dailymotion\.com\/video\//i,
    /^https?:\/\/[^/]+\.bandcamp\.com\/(track|album)\//i,
];

function isVideoPageURL(url) {
    return typeof url === 'string' && VIDEO_PAGE_PATTERNS.some((pattern) => pattern.test(url));
}

// The content script answers only from a frame that has a player.
async function pageHasMedia(tab) {
    if (!tab || typeof tab.id !== 'number' || !browser.tabs || typeof browser.tabs.sendMessage !== 'function') return false;
    const reply = await Promise.race([
        browser.tabs.sendMessage(tab.id, { type: 'safeguard:media:get' }).catch(() => null),
        new Promise((resolve) => setTimeout(() => resolve(null), 600)),
    ]);
    return Boolean(reply);
}

// How a download for this page is going: the app posts its jobs to the app
// group and the popup reads them while it is open.
const MEDIA_STATE_TEXT = {
    queued: ['popup_media_state_queued', 'Waiting to start…'],
    preparingTools: ['popup_media_state_tools', 'Getting download tools…'],
    downloading: ['popup_media_state_downloading', 'Downloading'],
    converting: ['popup_media_state_converting', 'Converting…'],
    addingToMusic: ['popup_media_state_music', 'Adding to Music…'],
    finished: ['popup_media_state_finished', 'Done'],
    failed: ['popup_media_state_failed', 'Download failed'],
    cancelled: ['popup_media_state_cancelled', 'Cancelled'],
};
const MEDIA_ACTIVE_STATES = new Set(['queued', 'preparingTools', 'downloading', 'converting', 'addingToMusic']);

// What to download and in which format; the last choice is kept.
const MEDIA_CHOICE_KEY = 'safeguard.mediaChoice';
const MEDIA_FORMATS = {
    video: [
        ['p1080', 'popup_media_q1080', '1080p'],
        ['p720', 'popup_media_q720', '720p'],
        ['p2160', 'popup_media_q2160', '4K'],
        ['best', 'popup_media_qbest', 'Best quality'],
    ],
    audio: [
        ['m4a', 'popup_media_m4a', 'M4A (AAC)'],
        ['mp3', 'popup_media_mp3', 'MP3'],
    ],
};

// The format last used for each kind, kept for next time.
function loadMediaFormats() {
    let saved = null;
    try { saved = JSON.parse(localStorage.getItem(MEDIA_CHOICE_KEY) || 'null'); } catch (_) { /* storage off */ }
    const pick = (kind) => {
        const ids = MEDIA_FORMATS[kind].map(([id]) => id);
        const wanted = saved && typeof saved[kind] === 'string' ? saved[kind] : '';
        return ids.includes(wanted) ? wanted : ids[0];
    };
    return { audio: pick('audio'), video: pick('video') };
}

function saveMediaFormats(formats) {
    try { localStorage.setItem(MEDIA_CHOICE_KEY, JSON.stringify(formats)); } catch (_) { /* storage off */ }
}

// Media: an Audio row and a Video row, each with its format and a Download
// button; a download under way shows its progress and Cancel below them.
const YOUTUBE_COOKIE_HOSTS = ['.youtube.com', 'youtube.com', 'www.youtube.com', 'music.youtube.com', 'm.youtube.com'];

// The signed-in Safari session as a Netscape cookie file; it goes to the app
// in memory only and is never stored by the extension.
async function youtubeCookieFile() {
    if (!browser.cookies?.getAll) return null;
    const found = await browser.cookies.getAll({ domain: 'youtube.com' });
    const rows = [];
    for (const c of found || []) {
        const domain = String(c.domain || '').toLowerCase();
        if (!YOUTUBE_COOKIE_HOSTS.includes(domain) || !c.name || !c.value || /[\t\r\n]/.test(c.name + c.value)) continue;
        const expiry = c.session || !c.expirationDate ? 0 : Math.floor(c.expirationDate);
        rows.push([(c.httpOnly ? '#HttpOnly_' : '') + domain, domain.startsWith('.') ? 'TRUE' : 'FALSE', c.path || '/',
            c.secure ? 'TRUE' : 'FALSE', expiry, c.name, c.value].join('\t'));
    }
    return rows.length ? `# Netscape HTTP Cookie File\n${rows.join('\n')}\n` : null;
}

function needsYouTubeVerification(url, error) {
    try {
        const page = new URL(url);
        return page.protocol === 'https:' && !page.username && !page.password
            && /^(?:(?:www\.|m\.|music\.)?youtube\.com|youtu\.be)$/i.test(page.hostname)
            && /sign in to confirm (?:you(?:['’]re| are) )?not a bot|HTTP Error 403: Forbidden/i.test(error || '');
    } catch { return false; }
}

function setupMediaDownloads(tab, showMessage) {
    const actions = document.getElementById('media-youtube-actions');
    const showStatus = (text) => {
        actions.hidden = true;
        showMessage(text);
    };
    const retry = document.getElementById('media-retry');
    retry.textContent = t('popup_media_retry', undefined, 'Retry');
    const rows = {
        audio: { select: document.getElementById('media-audio-format'), button: document.getElementById('media-audio') },
        video: { select: document.getElementById('media-video-format'), button: document.getElementById('media-video') },
    };
    if (!rows.audio.button || !rows.video.button) return;

    const formats = loadMediaFormats();
    const startLabel = t('popup_media_start', undefined, 'Download');
    let startedAt = 0;
    let timer = null;
    let doneTimer = null;
    let sawJob = false;
    let currentJob = null;
    // Cancel was pressed before Safe Guard reported the download: cancel it when it does.
    let cancelPending = false;
    let cancelPendingSince = 0;
    // Downloads cancelled here: the app may report them running a moment longer.
    const cancelledIDs = new Set();

    for (const kind of ['audio', 'video']) {
        const { select } = rows[kind];
        if (!select) continue;
        select.replaceChildren(...MEDIA_FORMATS[kind].map(([id, key, fallback]) => {
            const option = document.createElement('option');
            option.value = id;
            option.textContent = t(key, undefined, fallback);
            option.selected = id === formats[kind];
            return option;
        }));
        select.addEventListener('change', () => {
            formats[kind] = select.value;
            saveMediaFormats(formats);
        });
    }

    const setText = (button, text) => {
        const span = button.querySelector('.media-button-text');
        if (span) span.textContent = text; else button.textContent = text;
    };

    // The button itself shows how the download goes: it fills as the file
    // comes, and a click on it cancels. Nothing appears or goes away under
    // the rows, so the popup keeps its height.
    const render = (job) => {
        currentJob = job;
        clearTimeout(doneTimer);
        const active = job && MEDIA_ACTIVE_STATES.has(job.state);
        for (const [kind, { select, button }] of Object.entries(rows)) {
            const mine = job && job.kind === kind;
            if (select) select.disabled = Boolean(active);
            button.disabled = Boolean(active && !mine);
            button.classList.remove('is-busy', 'is-indeterminate', 'is-done');
            button.style.removeProperty('--progress');
            button.title = '';
            if (!mine) { setText(button, startLabel); continue; }
            if (active) {
                // Getting the tools has a percentage too: on a slow link it takes minutes.
                const percent = (job.state === 'downloading' || job.state === 'preparingTools') && job.progress >= 0
                    ? Math.round(job.progress * 100) : null;
                button.classList.add('is-busy');
                if (percent === null) button.classList.add('is-indeterminate');
                else button.style.setProperty('--progress', `${percent}%`);
                setText(button, percent !== null
                    ? `${percent}%`
                    : (job.state === 'converting' || job.state === 'addingToMusic'
                        ? t('popup_media_btn_converting', undefined, 'Converting')
                        : t('popup_media_btn_preparing', undefined, 'Preparing')));
                const [key, fallback] = MEDIA_STATE_TEXT[job.state] || ['', job.state];
                button.title = `${t(key, undefined, fallback)}${job.title ? ` — ${job.title}` : ''}. ${t('popup_media_btn_cancel_hint', undefined, 'Click to cancel.')}`;
            } else if (job.state === 'finished') {
                button.classList.add('is-done');
                setText(button, t('popup_media_btn_saved', undefined, 'Saved'));
                button.title = job.kind === 'audio' && job.addedToMusic
                    ? t('popup_media_done_music', undefined, 'Added to Music')
                    : (job.kind === 'audio'
                        ? t('popup_media_done_audio', undefined, 'Saved to Music › Safe Guard')
                        : t('popup_media_done_video', undefined, 'Saved to Movies › Safe Guard'));
                doneTimer = setTimeout(() => { startedAt = 0; render(null); }, 3000);
            } else {
                setText(button, startLabel);
                if (job.state === 'failed' && (needsYouTubeVerification(tab.url, job.error) || job.usedYouTubeSession)) {
                    const reason = /HTTP Error 403: Forbidden/i.test(job.error || '')
                        ? t('popup_media_youtube_forbidden', undefined, 'YouTube refused the file request (403).')
                        : job.usedYouTubeSession
                        ? t('popup_media_session_failed', undefined, 'YouTube rejected the download with the saved session.')
                        : t('popup_media_youtube_check', undefined, 'YouTube requires verification.');
                    // The retry sends the Safari session; say so in every case, and only then.
                    const sends = !job.usedYouTubeSession;
                    showStatus(sends ? `${reason} ${t('popup_media_session_consent', undefined, 'Retrying sends your signed-in YouTube cookies from Safari to the downloader for this one attempt. They are kept in a private temporary file only while it runs and deleted afterwards.')}` : reason);
                    setText(retry, sends ? t('popup_media_retry_session', undefined, 'Retry with my Safari session') : t('popup_media_retry', undefined, 'Retry'));
                    retry.onclick = () => (sends ? useSession(job) : start(kind));
                    actions.hidden = false;
                } else if (job.state === 'failed') {
                    showStatus(`${t('popup_media_state_failed', undefined, 'Download failed')}${job.error ? `: ${job.error}` : ''}`);
                }
                startedAt = 0;
                currentJob = null;
            }
        }
    };

    // The newest job for this page: the one just started, or one already running.
    const poll = async () => {
        let jobs = [];
        try {
            // Straight to the app: a background left over from before an update
            // may not relay this action yet.
            const response = await browser.runtime.sendNativeMessage('application.id', { action: 'getMediaDownloads' });
            jobs = Array.isArray(response?.jobs) ? response.jobs : [];
        } catch (_) { /* The app may still be starting. */ }
        const mine = jobs
            .filter((job) => !cancelledIDs.has(job.id))
            .filter((job) => job.url === tab.url
                && (job.id === trackedID || (startedAt && job.createdAt >= startedAt) || MEDIA_ACTIVE_STATES.has(job.state)
                    || (!startedAt && !sawJob && job.createdAt >= Date.now() - 600000)))
            .sort((a, b) => b.createdAt - a.createdAt)[0];
        if (!startedAt && mine && !MEDIA_ACTIVE_STATES.has(mine.state)
            && !(mine.state === 'failed' && (needsYouTubeVerification(tab.url, mine.error) || mine.usedYouTubeSession))) return;
        if (mine && cancelPending && MEDIA_ACTIVE_STATES.has(mine.state) && mine.id) {
            cancelPending = false;
            cancel(mine);
            return;
        }
        // Right after an accepted retry the app may still publish the old failure.
        if (mine && awaitingSession && mine.id === trackedID) {
            if (mine.usedYouTubeSession || MEDIA_ACTIVE_STATES.has(mine.state) || mine.state === 'finished'
                || Date.now() - awaitingSince > 10000) awaitingSession = false;
            else { clearTimeout(timer); timer = setTimeout(poll, 400); return; }
        }
        if (mine && !cancelPending) {
            if (!startedAt && MEDIA_ACTIVE_STATES.has(mine.state)) startedAt = mine.createdAt;
            sawJob = true;
            showStatus(mine.usedYouTubeSession && MEDIA_ACTIVE_STATES.has(mine.state)
                ? t('popup_media_session_active', undefined, 'Using the selected YouTube session for this attempt.') : '');
            render(mine);
        }
        const waited = Date.now() - startedAt;
        const keepGoing = mine ? MEDIA_ACTIVE_STATES.has(mine.state) : (startedAt && waited < 60000);
        if (!mine && startedAt && !sawJob && waited >= 15000) {
            showStatus(t('popup_media_no_news', undefined, 'Safe Guard has not started the download yet. Open Downloads from the menu bar.'));
        }
        clearTimeout(timer);
        if (cancelPending && !mine && Date.now() - cancelPendingSince < 60000) { timer = setTimeout(poll, 700); return; }
        if (cancelPending && !mine) cancelPending = false;
        if (keepGoing) timer = setTimeout(poll, 700);
        else if (!mine && startedAt && !sawJob) { startedAt = 0; render(null); }
    };

    let trackedID = '';
    let awaitingSession = false;
    let awaitingSince = 0;
    let sessionPending = false;
    // Runs only from the user's click: the Safari session leaves the page for
    // one attempt on one job and is not kept anywhere.
    const useSession = async (job) => {
        if (sessionPending || !job?.id) return;
        sessionPending = true;
        try {
            const cookies = await youtubeCookieFile();
            if (!cookies) { showStatus(t('popup_media_session_none', undefined, 'No YouTube session found in Safari. Sign in to YouTube and try again.')); return; }
            if (cookies.length > 512 * 1024) { showStatus(t('popup_media_session_large', undefined, 'The YouTube session in Safari is too large to send.')); return; }
            const reply = await browser.runtime.sendNativeMessage('application.id', {
                action: 'dashboard', command: 'retryYouTubeSession', value: job.id, cookies
            });
            if (!reply || reply.ok !== true) throw new Error((reply && reply.error) || 'failed');
            trackedID = job.id;
            awaitingSession = true;
            awaitingSince = Date.now();
            startedAt = job.createdAt || Date.now();
            sawJob = true;
            showStatus(t('popup_media_session_active', undefined, 'Using the selected YouTube session for this attempt.'));
            poll();
        } catch (error) {
            console.error('[SafeGuard] YouTube session retry failed:', error);
            showStatus(/too large/i.test(String(error?.message))
                ? t('popup_media_session_large', undefined, 'The YouTube session in Safari is too large to send.')
                : t('popup_media_failed', undefined, 'Safe Guard could not start the download.'));
        } finally { sessionPending = false; }
    };
    const start = async (kind) => {
        trackedID = '';
        awaitingSession = false;
        startedAt = Date.now();
        sawJob = false;
        cancelPending = false;
        showStatus('');
        render({ state: 'queued', kind, progress: -1, title: '' });
        try {
            const response = await browser.runtime.sendNativeMessage('application.id', {
                action: 'dashboard', command: 'startMedia', value: tab.url, kind, format: formats[kind]
            });
            if (!response || response.ok !== true) throw new Error((response && response.error) || 'failed');
            poll();
        } catch (error) {
            console.error('[SafeGuard] Media download failed:', error);
            startedAt = 0;
            render(null);
            showStatus(t('popup_media_failed', undefined, 'Safe Guard could not start the download.'));
        }
    };

    const cancel = async (job) => {
        // The button is free again at once; the app stops the download behind it.
        startedAt = startedAt || Date.now();
        render({ ...job, state: 'cancelled' });
        if (job.id) cancelledIDs.add(job.id);
        if (!job.id) {
            cancelPending = true;
            cancelPendingSince = Date.now();
            clearTimeout(timer);
            timer = setTimeout(poll, 300);
            return;
        }
        try {
            await browser.runtime.sendNativeMessage('application.id', { action: 'cancelMediaDownload', id: job.id });
        } catch (error) {
            console.error('[SafeGuard] Cancel failed:', error);
            showStatus(t('popup_media_cancel_failed', undefined, 'Safe Guard could not stop the download.'));
        }
        poll();
    };

    for (const kind of ['audio', 'video']) {
        rows[kind].button.addEventListener('click', () => {
            const job = currentJob;
            if (job && job.kind === kind && MEDIA_ACTIVE_STATES.has(job.state)) { cancel(job); return; }
            if (job && job.state === 'finished') { startedAt = 0; render(null); }
            start(kind);
        });
    }

    render(null);
    // A download under way for this page shows when the popup opens again.
    poll();
}


function setupListeners() {
    const rulesToggle = document.getElementById('zapper-rules-toggle');
    const rulesContainer = document.getElementById('zapper-rules');
    const disableToggle = document.getElementById('enable-toggle');
    const zapperEnabledToggle = document.getElementById('zapper-enabled-toggle');
    const zapperActivate = document.getElementById('zapper-activate');
    const zapperClear = document.getElementById('zapper-clear');
    const userscriptCommands = document.getElementById('userscript-commands');
    const userscriptsList = document.getElementById('userscripts-list');
    const userscriptsToggle = document.getElementById('userscripts-toggle');
    const resumeButton = document.getElementById('resume-blocking');
    const updateFiltersButton = document.getElementById('update-filters');

    if (updateFiltersButton) {
        const updateLabel = t('popup_button_update_filters', undefined, 'Update Filters');
        updateFiltersButton.title = updateLabel;
        updateFiltersButton.setAttribute('aria-label', updateLabel);
        updateFiltersButton.addEventListener('click', () => {
            if (updateFiltersButton.dataset.openInApp === 'true') {
                openSafeGuardApp('update-filters').catch((error) => {
                    console.error('[SafeGuard] Could not open Safe Guard:', error);
                });
                return;
            }
            startFilterUpdate().catch((error) => {
                console.error('[SafeGuard] Filter update action failed:', error);
            });
        });
    }

    const openAppButton = document.getElementById('open-app');
    if (openAppButton) {
        const openAppLabel = t('popup_button_open_short', undefined, 'Open Safe Guard');
        openAppButton.title = openAppLabel;
        openAppButton.setAttribute('aria-label', openAppLabel);
        openAppButton.addEventListener('click', () => {
            openAppFromHeader().catch((error) => {
                console.error('[SafeGuard] Could not open Safe Guard:', error);
            });
        });
    }

    if (userscriptsToggle) {
        userscriptsToggle.addEventListener('click', () => {
            setUserscriptsExpanded(!userscriptsExpanded);
        });
    }

    const filterListsToggle = document.getElementById('filter-lists-toggle');
    if (filterListsToggle) {
        filterListsToggle.addEventListener('click', () => {
            setFilterListsExpanded(!filterListsExpanded);
        });
    }

    const filterListsContainer = document.getElementById('filter-lists-list');
    if (filterListsContainer) {
        filterListsContainer.addEventListener('change', async (event) => {
            const input = getClosestTarget(event, 'input.filter-scope-toggle');
            if (!input || !host) return;
            const filterId = input.getAttribute('data-filter-id');
            const nextEnabled = input.checked;
            try {
                setError('');
                input.disabled = true;
                const response = await setSiteFilterListState(host, filterId, nextEnabled);
                renderSiteFilterLists(response, false);
                if (response && response.requiresFullApply) {
                    setError(t(
                        'popup_warning_open_app_to_apply',
                        undefined,
                        'Open Safe Guard to finish applying filters.'
                    ), { scrollToTop: false });
                }
            } catch (error) {
                console.error('[SafeGuard] Failed to update per-site filter scope:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                input.checked = !nextEnabled;
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    const cosmeticOverrideReset = document.getElementById('cosmetic-override-reset');
    if (cosmeticOverrideReset) {
        cosmeticOverrideReset.addEventListener('click', async () => {
            if (!host) return;
            try {
                setError('');
                cosmeticOverrideReset.disabled = true;
                const result = await setSiteCosmeticFilteringState(host, true, { reset: true });
                try {
                    await browser.runtime.sendMessage({ action: 'safeguard:clearCache' });
                } catch {}
                if (result && result.requiresFullApply) {
                    setError(t('popup_warning_open_app_to_apply', undefined, 'Open Safe Guard to finish applying filters.'), { scrollToTop: false });
                }
                await reloadActiveTab(tab && tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to reset cosmetic override:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    const autoplayOverrideReset = document.getElementById('autoplay-override-reset');
    if (autoplayOverrideReset) {
        autoplayOverrideReset.addEventListener('click', async () => {
            if (!host) return;
            try {
                setError('');
                autoplayOverrideReset.disabled = true;
                await setNoAutoplaySiteAllowed(host, false, { reset: true });
            } catch (error) {
                console.error('[SafeGuard] Failed to reset autoplay override:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    const openSiteOverridesBtn = document.getElementById('open-site-overrides');
    if (openSiteOverridesBtn) {
        openSiteOverridesBtn.addEventListener('click', () => {
            openSiteOverridesFromFooter(host).catch((error) => {
                console.error('[SafeGuard] Could not open Site Overrides:', error);
            });
        });
    }

    if (rulesToggle) {
        rulesToggle.addEventListener('click', async () => {
            try {
                setError('');
                const expanding = !zapperRulesExpanded;
                if (!expanding) {
                    setRulesExpanded(false);
                    return;
                }
                // Lay the rows out before the panel starts growing so the
                // height animation has its final size from the first frame.
                renderZapperRules(currentZapperRules);
                setRulesExpanded(true);
                const fetched = await getAuthoritativeZapperRules(host);
                const authoritative = Array.isArray(fetched) ? fetched : [];
                if (!zapperRulesExpanded) return;
                const changed = authoritative.length !== currentZapperRules.length
                    || authoritative.some((rule, index) => rule !== currentZapperRules[index]);
                currentZapperRules = authoritative;
                if (changed) renderZapperRules(currentZapperRules);
            } catch (error) {
                console.error('[SafeGuard] Failed to toggle rules:', error);
                setError(t('popup_error_load_rules', undefined, 'Failed to load rules.'));
            }
        });
    }

    if (rulesContainer) {
        rulesContainer.addEventListener('click', async (event) => {
            const element = getClosestTarget(event, 'button.rule-delete');
            if (!element) return;
            const idx = Number(element.getAttribute('data-index'));
            if (!Number.isFinite(idx) || idx < 0 || idx >= currentZapperRules.length) return;

            try {
                setError('');
                const next = currentZapperRules.slice();
                const [deleted] = next.splice(idx, 1);
                await saveZapperRules(host, next, { added: [], removed: [deleted] });
                currentZapperRules = await getAuthoritativeZapperRules(host);
                renderZapperRules(currentZapperRules);
                await updateZapperCount(host);
                await notifyZapperRulesChanged(tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to delete rule:', error);
                setError(t('popup_error_delete_rule', undefined, 'Failed to delete rule.'));
            }
        });
    }

    for (const toggle of [disableToggle, document.getElementById('site-enabled-toggle')].filter(Boolean)) {
        const allComponents = toggle.id === 'site-enabled-toggle';
        toggle.addEventListener('change', async () => {
            const generation = ++siteToggleGeneration;
            siteToggleInFlight = true;
            const next = !toggle.checked;
            const previousChecked = !toggle.checked;
            const targetHost = host;
            const targetTab = tab;
            try {
                if (!targetHost) {
                    toggle.checked = previousChecked;
                    return;
                }

                setError('');
                lockSiteControls();
                setStatus(next
                    ? t('popup_status_disabling', undefined, 'Disabling…')
                    : t('popup_status_enabling', undefined, 'Enabling…'), 'neutral');
                const updateResult = await setSiteDisabledState(targetHost, next, allComponents);
                try {
                    await browser.runtime.sendMessage({ action: 'safeguard:clearCache' });
                } catch (error) {
                    console.warn('[SafeGuard] Failed to clear configuration cache:', error);
                }
                const failedTargets = Number(updateResult && updateResult.failedTargets) || 0;
                const requiresFullApply = Boolean(updateResult && updateResult.requiresFullApply);
                if (requiresFullApply) {
                    setError(t(
                        'popup_warning_open_app_to_apply',
                        undefined,
                        'Open Safe Guard to finish applying filters.'
                    ), { scrollToTop: false });
                } else if (failedTargets > 0) {
                    setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                }
                toggle.checked = !next;
                if (requiresFullApply) {
                    setStatus(t('popup_status_pending', undefined, 'Pending'), 'neutral');
                } else {
                    setStatus(next
                        ? t('popup_status_disabled', undefined, 'Disabled')
                        : t('popup_status_active', undefined, 'Active'),
                    next ? 'disabled' : 'active');
                }
                await reloadActiveTab(targetTab && targetTab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to update disabled state:', error);
                // The native write can finish after the popup times out. Re-read
                // the authoritative state before treating this as a hard failure.
                let actuallyDisabled = null;
                try {
                    actuallyDisabled = await readSiteDisabledStateAfterTimeout(targetHost, allComponents);
                } catch (reconcileError) {
                    console.warn('[SafeGuard] Failed to reconcile site setting after error:', reconcileError);
                    actuallyDisabled = null;
                }
                if (typeof actuallyDisabled === 'boolean') {
                    toggle.checked = !actuallyDisabled;
                    if (actuallyDisabled === next) {
                        setStatus(next
                            ? t('popup_status_disabled', undefined, 'Disabled')
                            : t('popup_status_active', undefined, 'Active'),
                        next ? 'disabled' : 'active');
                        await reloadActiveTab(targetTab && targetTab.id);
                        return;
                    }
                } else {
                    toggle.checked = previousChecked;
                }
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                setStatus(t('popup_status_error', undefined, 'Error'), 'error');
            } finally {
                if (generation === siteToggleGeneration) {
                    siteToggleInFlight = false;
                    await refreshUi({ preserveError: true });
                }
            }
        });
    }

    if (zapperEnabledToggle) {
        zapperEnabledToggle.addEventListener('change', async () => {
            const nextEnabled = zapperEnabledToggle.checked;
            try {
                setError('');
                zapperEnabledToggle.disabled = true;
                const response = await setSiteZapperDisabled(host, !nextEnabled);
                const disabled = Boolean(response && response.disabled);
                zapperEnabledToggle.checked = !disabled;
                if (zapperActivate) {
                    zapperActivate.disabled = (disableToggle ? !disableToggle.checked : false) || disabled;
                }
                await reloadActiveTab(tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to update Zapper state:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                zapperEnabledToggle.checked = !nextEnabled;
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    const noAutoplaySiteToggle = document.getElementById('no-autoplay-site-toggle');

    const userscriptsSiteToggle = document.getElementById('userscripts-site-toggle');
    if (userscriptsSiteToggle) {
        userscriptsSiteToggle.addEventListener('change', async () => {
            const nextDisabled = !userscriptsSiteToggle.checked;
            try {
                setError('');
                userscriptsSiteToggle.disabled = true;
                await setUserScriptsSiteDisabled(host, nextDisabled);
                const page = await fetchPageUserScripts(tab && tab.url);
                userScriptsSiteDisabled = page.siteDisabled;
                renderPageUserScripts(page.scripts, false);
                await reloadActiveTab(tab && tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to update userscripts site setting:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                userscriptsSiteToggle.checked = nextDisabled;
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    if (noAutoplaySiteToggle) {
        noAutoplaySiteToggle.addEventListener('change', async () => {
            const nextBlocked = noAutoplaySiteToggle.checked;
            try {
                setError('');
                noAutoplaySiteToggle.disabled = true;
                await setNoAutoplaySiteAllowed(host, !nextBlocked);
            } catch (error) {
                console.error('[SafeGuard] Failed to update No Autoplay site setting:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                noAutoplaySiteToggle.checked = !nextBlocked;
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    const cosmeticSiteToggle = document.getElementById('cosmetic-site-toggle');
    if (cosmeticSiteToggle) {
        cosmeticSiteToggle.addEventListener('change', async () => {
            const nextEnabled = cosmeticSiteToggle.checked;
            const targetHost = host;
            const targetTab = tab;
            try {
                if (!targetHost) {
                    cosmeticSiteToggle.checked = !nextEnabled;
                    return;
                }
                setError('');
                cosmeticSiteToggle.disabled = true;
                const updateResult = await setSiteCosmeticFilteringState(targetHost, nextEnabled);
                try {
                    await browser.runtime.sendMessage({ action: 'safeguard:clearCache' });
                } catch (error) {
                    console.warn('[SafeGuard] Failed to clear configuration cache:', error);
                }
                const failedTargets = Number(updateResult && updateResult.failedTargets) || 0;
                const requiresFullApply = Boolean(updateResult && updateResult.requiresFullApply);
                if (requiresFullApply) {
                    setError(t(
                        'popup_warning_open_app_to_apply',
                        undefined,
                        'Open Safe Guard to finish applying filters.'
                    ), { scrollToTop: false });
                } else if (failedTargets > 0) {
                    setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                }
                cosmeticSiteToggle.checked = Boolean(updateResult && updateResult.enabled);
                await reloadActiveTab(targetTab && targetTab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to update cosmetic filtering setting:', error);
                setError(t('popup_error_update_site_setting', undefined, 'Failed to update site setting.'));
                cosmeticSiteToggle.checked = !nextEnabled;
            } finally {
                await refreshUi({ preserveError: true });
            }
        });
    }

    if (zapperActivate) {
        zapperActivate.addEventListener('click', async () => {
            try {
                setError('');
                await activateZapperInTab(tab.id);
                window.close();
            } catch (error) {
                console.error('[SafeGuard] Failed to activate zapper:', error);
                setError(t('popup_error_zapper_unavailable', undefined, 'Element Zapper is unavailable on this page.'));
            }
        });
    }

    if (userscriptsList) {
        userscriptsList.addEventListener('change', async (event) => {
            const input = getClosestTarget(event, 'input.userscript-toggle');
            if (!input || !tab || !tab.id) return;

            const scriptId = input.getAttribute('data-script-id') || '';
            const disabledForSite = !input.checked;
            try {
                setError('');
                input.disabled = true;
                const response = await setUserscriptSiteDisabled(scriptId, disabledForSite);
                if (!response || response.ok === false) {
                    throw new Error((response && response.error) || t('popup_error_update_userscript', undefined, 'Failed to update userscript setting.'));
                }
                currentPageUserScripts = currentPageUserScripts.map((script) => (
                    script.id === scriptId
                        ? { ...script, disabledForSite, running: !disabledForSite }
                        : script
                ));
                renderPageUserScripts(currentPageUserScripts, false);
                await reloadActiveTab(tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to update userscript site setting:', error);
                setError((error && error.message) || t('popup_error_update_userscript', undefined, 'Failed to update userscript setting.'));
                input.checked = !input.checked;
                input.disabled = false;
            }
        });
    }

    if (userscriptCommands) {
        userscriptCommands.addEventListener('click', async (event) => {
            const button = getClosestTarget(event, 'button.command-btn');
            if (!button || !tab || !tab.id) return;

            const bridgeId = button.getAttribute('data-bridge-id') || '';
            const commandId = button.getAttribute('data-command-id') || '';
            const frameId = Number(button.getAttribute('data-frame-id'));
            if (!bridgeId || !commandId || !Number.isFinite(frameId)) return;

            try {
                setError('');
                button.disabled = true;
                const response = await invokeUserscriptCommand(tab.id, frameId, bridgeId, commandId);
                if (!response || response.ok === false) {
                    throw new Error((response && response.error) || t('popup_error_load_popup', undefined, 'Failed to load popup.'));
                }
                await refreshUi();
            } catch (error) {
                console.error('[SafeGuard] Failed to invoke userscript menu command:', error);
                setError((error && error.message) || t('popup_error_load_popup', undefined, 'Failed to load popup.'));
                button.disabled = false;
            }
        });
    }

    if (resumeButton) {
        resumeButton.addEventListener('click', async () => {
            if (resumeInFlight) return;
            resumeInFlight = true;
            try {
                setError('');
                resumeButton.disabled = true;
                resumeButton.setAttribute('aria-busy', 'true');
                setStatus(t('popup_status_resuming', undefined, 'Resuming…'), 'neutral');
                const result = await resumeBlocking();
                if (result.status === 'unavailable') {
                    setError(t(
                        'popup_error_resume_unavailable',
                        undefined,
                        'Open Safe Guard to resume blocking.'
                    ));
                    resumeButton.disabled = false;
                    resumeButton.removeAttribute('aria-busy');
                    setStatus(t('popup_status_paused', undefined, 'Paused'), 'disabled');
                    return;
                }
                await refreshUi();
            } catch (error) {
                console.error('[SafeGuard] Failed to resume blocking:', error);
                setError(t('popup_error_resume_blocking', undefined, 'Failed to resume blocking.'));
                resumeButton.disabled = false;
                resumeButton.removeAttribute('aria-busy');
                setStatus(t('popup_status_paused', undefined, 'Paused'), 'disabled');
            } finally {
                resumeInFlight = false;
            }
        });
    }

    if (zapperClear) {
        zapperClear.addEventListener('click', async () => {
            try {
                setError('');
                const key = zapperStorageKey(host);
                await browser.storage.local.remove(key);
                const syncedRules = await syncRulesToNative(host, []);
                currentZapperRules = Array.isArray(syncedRules) ? syncedRules : [];
                await updateZapperCount(host);
                if (zapperRulesExpanded) renderZapperRules(currentZapperRules);
                await notifyZapperRulesChanged(tab.id);
                await reloadActiveTab(tab.id);
            } catch (error) {
                console.error('[SafeGuard] Failed to clear zaps:', error);
                setError(t('popup_error_clear_rules', undefined, 'Failed to clear zapper rules.'));
            }
        });
    }
}

// While the app finishes a resume, look again so the zapper and switches
// unlock once it commits.
let resumeRecheckTimer = null;
function scheduleResumeRecheck(resuming) {
    clearTimeout(resumeRecheckTimer);
    resumeRecheckTimer = resuming ? setTimeout(() => { refreshUi({ resumeRecheck: true }).catch(() => {}); }, 2000) : null;
}

// Each load supersedes the ones before it, so a slow answer for the
// previous page cannot overwrite the page the tab shows now.
let popupLoadGeneration = 0;

async function fetchPopupState(targetHost, targetUrl) {
    const message = { action: 'getPopupState' };
    if (targetHost) message.host = targetHost;
    if (typeof targetUrl === 'string' && targetUrl.length > 0) message.url = targetUrl;
    try {
        const response = await sendNativeMessage(message);
        if (!response || !normalizeBlockingPausedState(response.pauseState)) {
            return { supported: false };
        }
        return { supported: true, data: response };
    } catch (error) {
        const reason = String((error && error.message) || error || '');
        // Older background relays reject unknown actions with "Invalid popup native request".
        if (/Invalid popup native request/i.test(reason)) {
            return { supported: false };
        }
        // Preserve raw sender/timeout/transport failures (#896) without issuing 7 redundant calls.
        console.error('[SafeGuard] Failed to load batched popup state:', error);
        return { supported: true, error: reason };
    }
}

async function refreshUi(options = {}) {
    const generationAtStart = siteToggleGeneration;
    const load = ++popupLoadGeneration;
    const stale = () => load !== popupLoadGeneration;
    if (!siteToggleInFlight && !options.preserveError) {
        setError('');
    }
    const isMac = await isMacPlatform();
    if (stale()) return;
    const updateFiltersButton = document.getElementById('update-filters');
    if (updateFiltersButton) {
        updateFiltersButton.hidden = false;
        updateFiltersButton.dataset.openInApp = String(!isMac);
    }
    if (isMac) {
        refreshFilterUpdateStatus().catch((error) => {
            console.warn('[SafeGuard] Failed to restore filter update status:', error);
        });
    }
    // The resume poll reruns this every 2 s, and the background forces a reinstall
    // per request, so only a regular load asks for one.
    if (!options.resumeRecheck) {
        browser.runtime.sendMessage({ action: 'safeguard:installRemoveParamDNRRules', force: false }).catch((error) => {
            console.warn('[SafeGuard] Failed to refresh removeparam DNR rules:', error);
        });
    }

    const hostEl = document.getElementById('site-host');
    const disableToggle = document.getElementById('enable-toggle');
    const siteToggle = document.getElementById('site-enabled-toggle');
    if (siteToggle) siteToggle.disabled = true;
    const zapperEnabledToggle = document.getElementById('zapper-enabled-toggle');
    const zapperActivate = document.getElementById('zapper-activate');
    const rulesToggle = document.getElementById('zapper-rules-toggle');
    const userscriptsSection = document.getElementById('userscripts-section');
    const pausedPrompt = document.getElementById('paused-prompt');
    const pausedPromptTitle = document.getElementById('paused-prompt-title');
    const pausedPromptMessage = document.getElementById('paused-prompt-message');
    const resumeButton = document.getElementById('resume-blocking');

    const activeTab = await getActiveTabWithRetry();
    if (stale()) return;
    let pageSupport = getPageSupport(activeTab);
    let supportProbe = null;
    const tabUrlMissing = hasTabId(activeTab) && (
        typeof activeTab.url !== 'string' || activeTab.url.length === 0
    );
    if (!pageSupport.supported && tabUrlMissing) {
        supportProbe = await probeTabSupport(activeTab.id);
        if (stale()) return;
        if (supportProbe) {
            pageSupport = { supported: true, host: supportProbe.host };
        }
    }
    tab = activeTab;
    if (pageSupport.host !== host) lockSiteControls();
    host = pageSupport.host;
    void showYouTubeQuality(host);

    if (hostEl) hostEl.textContent = host || 'SafeGuard';
    const noSite = !pageSupport.supported;
    for (const id of ['blocker-group', 'blocker-section', 'site-filters-section', 'zapper-section']) {
        const el = document.getElementById(id);
        if (el) el.hidden = noSite;
    }
    const noSiteNote = document.getElementById('no-site-note');
    if (noSiteNote) noSiteNote.hidden = !noSite;
    const statusDot = document.getElementById('blocking-status');
    if (statusDot) statusDot.classList.toggle('gone', noSite);

    if (!pageSupport.supported) {
        setStatus(t('popup_status_unsupported', undefined, 'Unsupported'), 'neutral');
        if (disableToggle) disableToggle.disabled = true;
        if (zapperEnabledToggle) zapperEnabledToggle.disabled = true;
        if (pausedPrompt) pausedPrompt.hidden = true;
        if (resumeButton) resumeButton.hidden = true;
        if (zapperActivate) zapperActivate.disabled = true;
        if (rulesToggle) rulesToggle.disabled = true;
        currentPageUserScripts = [];
        userscriptsExpanded = false;
        renderPageUserScripts([], true);
        if (userscriptsSection) userscriptsSection.hidden = true;
        renderUserscriptCommands([]);
        await logExtensionDiagnostic({
            event: 'popup_support_fallback',
            source: 'popup',
            outcome: 'unsupported',
            reason: 'url_unsupported',
            tabId: tab && tab.id ? tab.id : '',
            url: tab && typeof tab.url === 'string' ? tab.url : '',
            host: pageSupport.host,
        });
        if (stale()) return;
        renderZapperCount('', 0);
        setRulesExpanded(false);
        setFilterListsExpanded(false);
        renderSiteFilterLists({ categories: [], lists: [] }, true);
        const noAutoplayState = await getNoAutoplayState('');
        if (stale()) return;
        updateNoAutoplayControls(noAutoplayState, { host: '', locked: true });
        updateCosmeticControls({ enabled: false, globalEnabled: true, overrideState: 'none' }, { host: '', locked: true });
        updateSiteOverridesFooter('', null, null);
        return;
    }

    const contentScriptReachablePromise = supportProbe
        ? Promise.resolve(supportProbe)
        : probeTabSupport(tab.id);
    const popupStatePromise = fetchPopupState(host, tab.url);

    setStatus(t('popup_status_checking', undefined, 'Checking…'), 'neutral');

    const batched = await popupStatePromise;
    if (stale()) return;

    let pauseState;
    let siteState;
    let siteFilterLists;
    let zapperState;
    let noAutoplayState;
    let cosmeticState;
    let page;

    if (batched.supported && batched.error !== undefined) {
        pauseState = { error: batched.error };
        siteState = { disabled: null, whitelisted: false, allDisabled: null };
        siteFilterLists = { categories: [], lists: [] };
        zapperState = { rules: [], disabled: false };
        noAutoplayState = { enabled: false, siteAllowed: false, globalEnabled: false, overrideState: 'none' };
        cosmeticState = { enabled: null, globalEnabled: true, overrideState: 'none' };
        page = { scripts: [], siteDisabled: false };
    } else if (batched.supported && batched.data) {
        const data = batched.data;
        pauseState = normalizeBlockingPausedState(data.pauseState);
        [siteState, siteFilterLists, zapperState, noAutoplayState, cosmeticState, page] = await Promise.all([
            data.siteState && typeof data.siteState === 'object'
                ? Promise.resolve(normalizeSiteDisabledState(data.siteState))
                : getSiteDisabledState(host),
            data.siteFilterLists && typeof data.siteFilterLists === 'object'
                ? Promise.resolve(normalizeSiteFilterLists(data.siteFilterLists))
                : getSiteFilterLists(host),
            getAuthoritativeZapperState(host, normalizeNativeZapperState(data.zapperState) ? data.zapperState : undefined),
            getNoAutoplayState(host, isNativeNoAutoplayState(data.noAutoplayState) ? data.noAutoplayState : undefined),
            data.cosmeticState && typeof data.cosmeticState === 'object'
                ? Promise.resolve(normalizeSiteCosmeticFilteringState(data.cosmeticState))
                : getSiteCosmeticFilteringState(host),
            data.pageUserScripts && Array.isArray(data.pageUserScripts.userScripts)
                ? Promise.resolve(normalizePageUserScripts(data.pageUserScripts))
                : fetchPageUserScripts(tab.url),
        ]);
    } else {
        [pauseState, siteState, siteFilterLists, zapperState, noAutoplayState, cosmeticState, page] = await Promise.all([
            getBlockingPausedState(),
            getSiteDisabledState(host),
            getSiteFilterLists(host),
            getAuthoritativeZapperState(host),
            getNoAutoplayState(host),
            getSiteCosmeticFilteringState(host),
            fetchPageUserScripts(tab.url),
        ]);
    }
    if (stale()) return;
    const disabled = siteState.disabled;
    siteWhitelisted = siteState.whitelisted;
    allSiteComponentsDisabled = siteState.allDisabled;
    if (pauseState.error !== undefined) {
        setStatus(t('popup_status_error', undefined, 'Error'), 'disabled');
        // The raw reason is what tells a support screenshot apart from #896.
        setError(`${t('popup_error_load_popup', undefined, 'Failed to load popup.')} (${pauseState.error})`);
        if (disableToggle) disableToggle.disabled = true;
        if (zapperEnabledToggle) zapperEnabledToggle.disabled = true;
        if (zapperActivate) zapperActivate.disabled = true;
        if (resumeButton) resumeButton.disabled = true;
        if (pausedPrompt) pausedPrompt.hidden = true;
        if (resumeButton) resumeButton.hidden = true;
        updateNoAutoplayControls(noAutoplayState, { host, locked: true });
        updateCosmeticControls(cosmeticState, { host, locked: true });
        return;
    }

    const blockingPaused = pauseState.paused;
    const needsAppUpgrade = pauseState.needsAppUpgrade === true;
    // The app keeps everything paused until a resume's reload commits. Saying
    // Paused then contradicts the app, which already shows blocking on.
    const resuming = blockingPaused && pauseState.resuming === true;
    const resumeAvailable = pauseState.resumeAvailable;
    scheduleResumeRecheck(resuming);
    const filtersPaused = pauseState.filtersPaused;
    const userScriptsPaused = pauseState.userScriptsPaused;
    const zapperPaused = pauseState.elementZapperPaused;
    const partiallyPaused = blockingPaused && !(
        filtersPaused && userScriptsPaused && zapperPaused
    );
    const siteDisabled = disabled === true;
    const siteDisabledUnknown = disabled === null;
    const skipSiteToggleCommit = siteToggleInFlight || generationAtStart !== siteToggleGeneration;
    const zapperRulesDisabled = zapperState.disabled === true;
    if (disableToggle) {
        if (siteDisabledUnknown) {
            disableToggle.disabled = true;
        } else if (!skipSiteToggleCommit) {
            disableToggle.checked = !siteDisabled;
            // A whitelisted site is off as a whole; that is undone in Site Settings.
            disableToggle.disabled = filtersPaused || siteWhitelisted;
        }
    }
    if (siteToggle && !skipSiteToggleCommit) {
        siteToggle.checked = allSiteComponentsDisabled === false;
        siteToggle.disabled = blockingPaused || siteWhitelisted || allSiteComponentsDisabled === null;
    }
    if (pausedPrompt) pausedPrompt.hidden = !blockingPaused || resuming;
    const pauseButton = document.getElementById('pause-blocking');
    if (pauseButton && !pauseInFlight) pauseButton.hidden = blockingPaused || resuming;
    if (resumeButton) {
        const resumeLabel = t('popup_button_resume_blocking', undefined, 'Resume Blocking');
        resumeButton.title = resumeLabel;
        resumeButton.setAttribute('aria-label', resumeLabel);
        resumeButton.hidden = !(blockingPaused && resumeAvailable) || resuming;
        resumeButton.disabled = !(blockingPaused && resumeAvailable);
        resumeButton.removeAttribute('aria-busy');
    }
    if (pausedPromptTitle) {
        pausedPromptTitle.textContent = t('popup_paused_prompt_title', undefined, 'Protection Paused');
    }
    if (pausedPromptMessage) {
        if (partiallyPaused) {
            const pausedNames = [];
            if (filtersPaused) pausedNames.push(t('popup_content_filtering', undefined, 'Content Filtering'));
            if (zapperPaused) pausedNames.push(t('popup_element_zapper', undefined, 'Element Zapper'));
            if (userScriptsPaused) pausedNames.push(t('popup_userscripts', undefined, 'Userscripts & Userstyles'));
            pausedPromptMessage.textContent = pausedNames.join(', ');
            pausedPromptMessage.hidden = pausedNames.length === 0;
        } else {
            pausedPromptMessage.textContent = '';
            pausedPromptMessage.hidden = true;
        }
    }
    // Only the master whitelist turns the rest of the panel off. Content
    // Filtering alone leaves the zapper, autoplay, and userscripts usable.
    if (zapperEnabledToggle) {
        zapperEnabledToggle.checked = !zapperRulesDisabled;
        zapperEnabledToggle.disabled = siteWhitelisted || zapperPaused || siteToggleInFlight;
    }
    const allPaused = filtersPaused && userScriptsPaused && zapperPaused;
    updateNoAutoplayControls(noAutoplayState, { host, siteDisabled: siteWhitelisted || allPaused, locked: siteToggleInFlight });
    updateCosmeticControls(cosmeticState, {
        host,
        siteDisabled: siteWhitelisted || siteDisabled || filtersPaused,
        locked: siteToggleInFlight,
    });
    if (needsAppUpgrade && !blockingPaused && !options.preserveError) {
        setError(t(
            'popup_warning_open_app_to_finish_update',
            undefined,
            'Open Safe Guard to finish updating and restore script and cosmetic blocking.'
        ));
    }
    const shouldCommitSiteStatus = !skipSiteToggleCommit || blockingPaused;
    if (shouldCommitSiteStatus) {
        if (resuming) {
            setStatus(t('popup_status_resuming', undefined, 'Resuming…'), 'neutral');
        } else if (needsAppUpgrade && !blockingPaused) {
            setStatus(t('popup_status_update_pending', undefined, 'Update Pending'), 'neutral');
        } else if ((siteDisabledUnknown || allSiteComponentsDisabled === null) && !blockingPaused) {
            setStatus(t('popup_status_unavailable', undefined, 'Unavailable'), 'neutral');
        } else {
            setStatus(
                blockingPaused && !partiallyPaused
                    ? t('popup_status_paused', undefined, 'Paused')
                    : blockingPaused
                        ? t('popup_status_partially_paused', undefined, 'Partially Paused')
                        : allSiteComponentsDisabled
                            ? t('popup_status_disabled', undefined, 'Disabled')
                            : t('popup_status_active', undefined, 'Active'),
                blockingPaused ? 'paused' : (allSiteComponentsDisabled ? 'disabled' : 'active')
            );
        }
    }

    if (zapperActivate) {
        zapperActivate.disabled = siteWhitelisted || zapperPaused || zapperRulesDisabled;
    }
    if (rulesToggle) {
        rulesToggle.disabled = zapperPaused;
    }
    userScriptsSiteDisabled = page.siteDisabled;
    renderPageUserScripts(page.scripts, siteWhitelisted || userScriptsPaused || siteToggleInFlight);
    currentZapperRules = zapperState.rules;
    renderZapperCount(host, currentZapperRules.length);
    const zapperClear = document.getElementById('zapper-clear');
    if (zapperClear) zapperClear.disabled = zapperPaused || currentZapperRules.length === 0;
    renderSiteFilterLists(siteFilterLists, filtersPaused || siteWhitelisted || siteDisabled || siteToggleInFlight);
    if (zapperRulesExpanded) {
        renderZapperRules(currentZapperRules);
    }
    updateSiteOverridesFooter(host, siteState, zapperState);
    const contentScriptReachable = await contentScriptReachablePromise;
    if (stale()) return;
    if (!options.visibilityCorrected && contentScriptReachable && contentScriptReachable.visible === false) {
        const visibleTab = await findVisibleActiveTab(tab.id);
        if (stale()) return;
        if (visibleTab) {
            boundTabId = visibleTab.id;
            await refreshUi({ ...options, visibilityCorrected: true });
            return;
        }
    }
    const commands = contentScriptReachable ? await fetchUserscriptCommands(tab.id) : [];
    if (stale()) return;
    renderUserscriptCommands(commands);
}

function loadPopup() {
    const load = refreshUi();
    const generation = popupLoadGeneration;
    return withTimeout(load, POPUP_LOAD_TIMEOUT_MS, 'Popup load timed out.').catch((error) => {
        console.error('[SafeGuard] Popup load failed:', error);
        setError(t('popup_error_load_popup', undefined, 'Failed to load popup.'));
        // A slow cold start can still finish after the timeout; then the error goes away.
        load.then(() => {
            if (generation === popupLoadGeneration) setError('');
        }, () => {});
    });
}

// An open popup follows its window's tab when that tab navigates or the user
// switches tabs. A hidden popup waits and loads once it is shown again.
let followTabTimer = null;
let followTabPending = false;
function scheduleTabReload() {
    clearTimeout(followTabTimer);
    if (document.hidden) {
        followTabPending = true;
        return;
    }
    followTabTimer = setTimeout(loadPopup, 100);
}

function followActiveTab() {
    browser.tabs.onActivated.addListener((info) => {
        if (!tab || tab.windowId === undefined || info.windowId === tab.windowId) {
            if (typeof info.tabId === 'number' && info.tabId > 0) {
                boundTabId = info.tabId;
            }
            scheduleTabReload();
        }
    });
    browser.tabs.onUpdated.addListener((tabId, changeInfo, updatedTab) => {
        const followed = tab ? tabId === tab.id : Boolean(updatedTab && updatedTab.active);
        if (followed && (changeInfo.url || changeInfo.status === 'complete')) scheduleTabReload();
    });
    document.addEventListener('visibilitychange', () => {
        if (document.hidden || !followTabPending) return;
        followTabPending = false;
        scheduleTabReload();
    });
    window.addEventListener('pagehide', () => {
        clearTimeout(followTabTimer);
        followTabTimer = null;
    });
}

// Safe Guard has no menu bar item: the popup is how it is reached. These open
// the app's windows and pause blocking everywhere.
let pauseInFlight = false;

async function openAppWindow(section, value = '') {
    const base = browser.runtime.getURL('pages/settings/index.html');
    const url = base + '#' + section + '?' + new URLSearchParams({ value });
    const tabs = await browser.tabs.query({ currentWindow: true });
    const existing = tabs.find(tab => tab.url?.split('#')[0] === base);
    if (existing) await browser.tabs.update(existing.id, { url, active: true });
    else await browser.tabs.create({ url, active: true });
    window.close();
}

async function pauseAllBlocking() {
    const button = document.getElementById('pause-blocking');
    if (!button || pauseInFlight) return;
    pauseInFlight = true;
    button.disabled = true;
    setError('');
    setStatus(t('popup_status_pausing', undefined, 'Pausing…'), 'neutral');
    try {
        const response = await sendNativeMessage({ action: 'pauseBlocking' });
        if (!response || response.ok !== true) {
            throw new Error((response && response.error) || 'Pause failed');
        }
        // The app may have to start first; give it a while to commit.
        for (let attempt = 0; attempt < 40; attempt += 1) {
            await sleep(500);
            const state = await sendNativeMessage({ action: 'getBlockingPausedState' }).catch(() => null);
            if (state && state.paused === true) break;
        }
    } catch (error) {
        console.error('[SafeGuard] Failed to pause blocking:', error);
        setError(t('popup_error_pause_blocking', undefined, 'Could not pause blocking.'));
    } finally {
        pauseInFlight = false;
        button.disabled = false;
        await refreshUi().catch(() => {});
    }
}

async function showActiveDownloads() {
    const badge = document.getElementById('downloads-active');
    if (!badge) return;
    let jobs = [];
    try {
        const response = await browser.runtime.sendNativeMessage('application.id', { action: 'getMediaDownloads' });
        jobs = Array.isArray(response?.jobs) ? response.jobs : [];
    } catch (_) { /* The app may not be running: nothing is downloading. */ }
    const active = jobs.filter((job) => MEDIA_ACTIVE_STATES.has(job.state)).length;
    badge.textContent = String(active);
    badge.hidden = active === 0;
}

function setupAppLinks() {
    const pauseButton = document.getElementById('pause-blocking');
    if (pauseButton) {
        const label = t('popup_button_pause_blocking', undefined, 'Pause Blocking Everywhere');
        pauseButton.title = label;
        pauseButton.setAttribute('aria-label', label);
        pauseButton.hidden = false;
        pauseButton.addEventListener('click', () => { void pauseAllBlocking(); });
    }
    const links = { 'open-downloads': 'downloads', 'open-filters': 'filters', 'open-settings': 'settings' };
    for (const [id, destination] of Object.entries(links)) {
        const button = document.getElementById(id);
        if (!button) continue;
        button.addEventListener('click', () => {
            openAppWindow(destination).catch((error) => console.error('[SafeGuard] Could not open Safe Guard:', error));
        });
    }
    void showActiveDownloads();
}

// Privacy: a profile of protections for every site, per-site exceptions, kept
// logins and the browser a site is shown. The settings stay in the extension;
// privacy-core.js installs them.
const PRIVACY_SWITCHES = [
    ['httpsOnly', 'popup_privacy_https', 'HTTPS only'],
    ['warnings', 'popup_privacy_warnings', 'Warn about fake and unsafe pages'],
    ['webrtc', 'popup_privacy_webrtc', 'Hide IP address from WebRTC'],
    ['fingerprint', 'popup_privacy_fingerprint', 'Blur the fingerprint'],
    ['referer', 'popup_privacy_referer', 'No Referer to other sites'],
    ['notifications', 'popup_privacy_notifications', 'No notification requests'],
    ['cookies', 'popup_privacy_cookies', 'Delete cookies of closed sites'],
];

async function setupPrivacySection() {
    const el = (id) => document.getElementById(id);
    const profileSelect = el('privacy-profile');
    const siteToggle = el('privacy-site-toggle');
    const keepRow = el('privacy-keep-row');
    const keepToggle = el('privacy-keep-cookies');
    const agentSelect = el('privacy-ua');
    const identitySelect = el('privacy-identity');
    const switchesBox = el('privacy-switches');
    const summary = el('privacy-summary');
    if (!profileSelect || !siteToggle || !agentSelect || !identitySelect || !switchesBox) return;

    let settings = await loadPrivacy();
    const activeTab = await getActiveTab().catch(() => null);
    let site = '';
    let pageURL = null;
    try {
        pageURL = new URL(activeTab && activeTab.url ? activeTab.url : '');
        if (pageURL.protocol === 'http:' || pageURL.protocol === 'https:') site = normalizeHost(pageURL.hostname);
    } catch (_) { /* No web page in the tab. */ }
    for (const row of document.querySelectorAll('.privacy-site-row')) row.hidden = !site;

    const option = (value, text) => {
        const item = document.createElement('option');
        item.value = value;
        item.textContent = text;
        return item;
    };
    agentSelect.replaceChildren(option('', t('popup_privacy_ua_safari', undefined, 'Safari (as is)')),
        ...Object.entries(USER_AGENTS).map(([key, agent]) => option(key, agent.name)));
    identitySelect.replaceChildren(option('', t('popup_privacy_identity_real', undefined, 'As is')),
        ...Object.entries(IDENTITIES).map(([key, identity]) => option(key, t(`identity_${key.replace('-', '_')}`, undefined, identity.name))));

    const switches = {};
    switchesBox.replaceChildren();
    for (const [key, labelKey, fallback] of PRIVACY_SWITCHES) {
        const row = document.createElement('div');
        row.className = 'toggle-row';
        const label = document.createElement('div');
        label.className = 'label';
        label.id = `privacy-${key}-title`;
        label.textContent = t(labelKey, undefined, fallback);
        const wrap = document.createElement('label');
        wrap.className = 'switch';
        const input = document.createElement('input');
        input.type = 'checkbox';
        input.setAttribute('aria-labelledby', label.id);
        const slider = document.createElement('span');
        slider.className = 'slider';
        slider.setAttribute('aria-hidden', 'true');
        wrap.append(input, slider);
        row.append(label, wrap);
        switchesBox.append(row);
        switches[key] = input;
    }

    const render = () => {
        profileSelect.value = settings.profile;
        const excepted = Boolean(matchingSite(site, settings.exceptions));
        siteToggle.checked = !excepted;
        if (keepRow) keepRow.hidden = !site || !settings.cookies;
        if (keepToggle) keepToggle.checked = Boolean(matchingSite(site, settings.keepCookies));
        const agentSite = matchingSite(site, Object.keys(settings.userAgents));
        agentSelect.value = agentSite ? settings.userAgents[agentSite] : '';
        identitySelect.value = settings.identity || '';
        let count = settings.identity ? 1 : 0;
        for (const [key, input] of Object.entries(switches)) {
            input.checked = settings[key] === true;
            if (input.checked) count += 1;
        }
        if (summary) summary.textContent = `${count}/${PRIVACY_SWITCHES.length + 1}`;
    };

    const commit = async (next, reload) => {
        try {
            settings = await savePrivacy(next);
            setError('');
        } catch (error) {
            console.error('[SafeGuard] Privacy change failed:', error);
            setError(t('popup_error_privacy', undefined, 'Could not change privacy settings.'));
        }
        render();
        if (reload && activeTab && typeof activeTab.id === 'number') await reloadActiveTab(activeTab.id);
    };
    const copy = () => JSON.parse(JSON.stringify(settings));

    profileSelect.addEventListener('change', () => commit(withProfile(copy(), profileSelect.value), Boolean(site)));
    identitySelect.addEventListener('change', () => commit(withSwitch(copy(), 'identity', identitySelect.value), Boolean(site)));
    for (const [key, input] of Object.entries(switches)) {
        input.addEventListener('change', () => commit(withSwitch(copy(), key, input.checked), Boolean(site) && key !== 'cookies'));
    }
    siteToggle.addEventListener('change', async () => {
        const next = copy();
        const listed = matchingSite(site, next.exceptions);
        if (siteToggle.checked) next.exceptions = next.exceptions.filter((entry) => entry !== listed);
        else if (!listed) next.exceptions.push(site);
        await commit(next, false);
        // A site that failed over HTTPS shows an error page, which no script
        // can reach: open it over HTTP now that it is an exception.
        if (!siteToggle.checked && settings.httpsOnly && pageURL && pageURL.protocol === 'https:' && activeTab) {
            const reachable = await browser.scripting.executeScript({ target: { tabId: activeTab.id }, func: () => true })
                .then(() => true, () => false);
            if (!reachable) {
                await browser.tabs.update(activeTab.id, { url: pageURL.href.replace(/^https:/, 'http:') });
                return;
            }
        }
        if (activeTab && typeof activeTab.id === 'number') await reloadActiveTab(activeTab.id);
    });
    if (keepToggle) {
        keepToggle.addEventListener('change', () => {
            const next = copy();
            const listed = matchingSite(site, next.keepCookies);
            if (keepToggle.checked) { if (!listed) next.keepCookies.push(site); }
            else next.keepCookies = next.keepCookies.filter((entry) => entry !== listed);
            void commit(next, false);
        });
    }
    agentSelect.addEventListener('change', () => {
        const next = copy();
        const listed = matchingSite(site, Object.keys(next.userAgents));
        if (listed) delete next.userAgents[listed];
        if (agentSelect.value) next.userAgents[site] = agentSelect.value;
        void commit(next, true);
    });
    render();
}

// The popup is one short list: the site, its filters and, on a video page, the
// download buttons. The sections the design dropped carry the class "gone".
function setupPanes() {
    const bar = document.getElementById('pane-tabs');
    if (bar) bar.hidden = true;
    for (const pane of document.querySelectorAll('.pane')) pane.hidden = pane.classList.contains('gone');
}

// Safari keeps the blocked-request count on the toolbar badge; show it here
// too when Safari lets the popup read it.
async function setupBlockedCount() {
    const line = document.getElementById('blocked-count');
    if (!line || !browser.action || typeof browser.action.getBadgeText !== 'function') return;
    const tab = await getActiveTab().catch(() => null);
    if (!tab || typeof tab.id !== 'number') return;
    const text = await browser.action.getBadgeText({ tabId: tab.id }).catch(() => '');
    const count = Number.parseInt(String(text || '').replace(/\D/g, ''), 10);
    if (!Number.isFinite(count)) return;
    line.textContent = t('popup_blocked_count', [String(count)], `Blocked: ${count}`);
    line.hidden = false;
}

document.addEventListener('DOMContentLoaded', () => {
    localizeStaticPopupText();
    setupPanes();
    setupListeners();
    setupAppLinks();
    setupPrivacySection().catch((error) => console.error('[SafeGuard] Privacy section failed:', error));
    setupMediaSection().catch((error) => console.error('[SafeGuard] Media section failed:', error));
    setupBlockedCount().catch(() => {});
    followActiveTab();
    loadPopup();
});
