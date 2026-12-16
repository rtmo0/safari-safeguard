// The page Safe Guard shows instead of a distracting site during focus mode.
(() => {
    'use strict';
    const KEY = 'safeguardFocusV1';
    const t = (key, fallback, substitutions) => browser.i18n.getMessage(key, substitutions) || fallback;
    for (const node of document.querySelectorAll('[data-i18n]')) {
        const text = t(node.getAttribute('data-i18n'), '');
        if (text) node.textContent = text;
    }
    const target = new URLSearchParams(location.search).get('url') || '';
    const safeTarget = /^https?:\/\//i.test(target) ? target : '';
    let host = '';
    try { host = new URL(safeTarget).hostname.replace(/^www\./, ''); } catch {}
    document.getElementById('site').textContent = host;
    const remaining = document.getElementById('remaining');

    let until = 0;
    const tick = () => {
        const left = Math.max(0, until - Date.now());
        if (!left) {
            // Focus is over: carry on to the page that was asked for.
            if (safeTarget) location.replace(safeTarget);
            remaining.textContent = '';
            return;
        }
        const minutes = Math.floor(left / 60000);
        const seconds = Math.floor((left % 60000) / 1000);
        remaining.textContent = minutes >= 60
            ? `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`
            : `${minutes}:${String(seconds).padStart(2, '0')}`;
    };
    browser.storage.local.get(KEY).then((stored) => {
        until = Number(stored?.[KEY]?.until) || 0;
        tick();
        setInterval(tick, 1000);
    });
    browser.storage.onChanged.addListener((changes, area) => {
        if (area === 'local' && changes[KEY]) {
            until = Number(changes[KEY].newValue?.until) || 0;
            tick();
        }
    });
    document.getElementById('back').addEventListener('click', async () => {
        const tab = await browser.tabs.getCurrent().catch(() => null);
        if (tab && typeof tab.id === 'number') await browser.tabs.remove(tab.id).catch(() => {});
        else window.close();
    });
    document.getElementById('stop').addEventListener('click', async () => {
        const stored = await browser.storage.local.get(KEY).catch(() => ({}));
        await browser.storage.local.set({ [KEY]: { ...(stored?.[KEY] || {}), until: 0 } });
    });
})();
