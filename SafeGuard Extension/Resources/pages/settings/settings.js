import {loadPrivacy, savePrivacy, withSwitch, withProfile, normalizeHost} from '../../privacy-core.js';

const $ = selector => document.querySelector(selector);
const ru = (browser.i18n.getUILanguage?.() || navigator.language).startsWith('ru');
const t = (a,b) => ru ? a : b;
document.documentElement.lang = t('ru','en');
const pages = {
    filters: [t('Фильтры','Filters'),'M12 2 3 6v6q0 6 9 10 9-4 9-10V6Z M8 12l3 3 5-6'],
    protection: [t('Защита','Protection'),'M12 2 3 6v6q0 6 9 10 9-4 9-10V6Z M12 7v9 M8 12h8'],
    scripts: [t('Скрипты','Userscripts'),'M7 6 1 12l6 6 M17 6l6 6-6 6 M14 3l-4 18'],
    websites: [t('Сайты','Websites'),'M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0 M2 12h20 M12 2q-9 10 0 20 9-10 0-20'],
    privacy: [t('Приватность','Privacy'),'M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 14v3'],
    search: [t('Поиск','Search'),'M3 10a7 7 0 1 0 14 0 7 7 0 1 0-14 0 M15 15l6 6'],
    network: [t('Сеть','Network'),'M2 8q10-9 20 0 M5 12q7-6 14 0 M8 16q4-3 8 0 M12 20h.1'],
    media: [t('Медиа','Media'),'M4 12a8 8 0 1 0 16 0 8 8 0 1 0-16 0 M10 8l6 4-6 4Z'],
    downloads: [t('Загрузки','Downloads'),'M12 3v12 M6 10l6 6 6-6 M3 16v5h18v-5'],
    settings: [t('Настройки','Settings'),'M3 6h5m5 0h8M3 12h11m5 0h2M3 18h3m5 0h10 M8 4h5v4H8z M14 10h5v4h-5z M6 16h5v4H6z']
};
let page, state, generation = 0, timer, saving = false;
const content = $('#content');
function el(tag, text, cls) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (cls) node.className = cls;
    return node;
}
for (const [id,[title,path]] of Object.entries(pages)) {
    const link = el('a',title);
    link.href = '#' + id;
    const icon = document.createElementNS('http://www.w3.org/2000/svg','svg');
    icon.setAttribute('viewBox','0 0 24 24');
    icon.setAttribute('aria-hidden','true');
    const drawing = document.createElementNS(icon.namespaceURI,'path');
    drawing.setAttribute('d',path);
    icon.append(drawing);
    link.prepend(icon);
    $('nav').append(link);
}
function notice(text = '', error = false) {
    $('#notice').textContent = text;
    $('#notice').className = error ? 'error' : '';
}
async function native(message) {
    const result = await browser.runtime.sendNativeMessage('application.id',message);
    if (!result || result.error || result.ok === false) throw Error(result?.error || t('Нет ответа от SafeGuard','SafeGuard did not respond'));
    return result;
}
const call = (command,value = '',enabled = false) => native({action:'dashboard',command,value,enabled});
async function change(fn) {
    if (saving) return;
    saving = true;
    clearTimeout(timer);
    content.inert = $('#actions').inert = true;
    notice(t('Сохранение…','Saving…'));
    let failure;
    try {
        const section = page;
        await fn();
        if (['search','websites','scripts','protection','filters','settings'].includes(section)) {
            await browser.runtime.sendMessage?.({action:'safeguard:settingsChanged',section}).catch(()=>{});
        }
    } catch (e) { failure = e.message; }
    finally {
        saving = false;
        content.inert = $('#actions').inert = false;
        await load(true);
        if (failure) notice(failure,true);
    }
}
function button(title, fn, primary = false) {
    const b = el('button',title,primary ? 'primary' : '');
    b.type = 'button';
    b.onclick = () => change(fn);
    return b;
}
function toggle(label,checked,fn) {
    const input = el('input');
    input.type = 'checkbox';
    input.setAttribute('switch','');
    input.setAttribute('aria-label',label);
    input.checked = !!checked;
    input.onchange = () => change(() => fn(input.checked));
    return input;
}
function select(label, options, current, fn) {
    const s = el('select');
    s.setAttribute('aria-label',label);
    for (const [key,name] of Object.entries(options)) s.add(new Option(name,key));
    s.value = String(current);
    if (fn) s.onchange = () => change(() => fn(s.value));
    return s;
}
function row(title,detail,...controls) {
    const r = el('div',null,'row');
    const label = el('div',title,'label');
    if (detail) label.append(el('small',detail));
    const actions = el('div',null,'controls');
    actions.append(...controls);
    r.append(label,actions);
    return r;
}
function card(...rows) {
    const c = el('div',null,'card');
    c.append(...rows);
    return c;
}
function heading(title) { return el('h2',title); }
function form(placeholder,title,fn,initial = '') {
    const f = el('form',null,'row');
    const input = el('input');
    input.placeholder = placeholder;
    input.setAttribute('aria-label',placeholder);
    input.required = true;
    input.value = initial;
    const submit = el('button',title,'primary');
    f.append(input,submit);
    f.onsubmit = e => { e.preventDefault(); if (input.value.trim()) change(() => fn(input.value.trim())); };
    return f;
}
const sw = (title,key,detail) => row(title,detail,toggle(title,state[key],on=>call(key,'',on)));
const pick = (title,key,options) => row(title,'',select(title,options,state[key],v=>call(key,v)));
function pair(first,second,command) {
    const target = el('input');
    target.placeholder = second;
    target.setAttribute('aria-label',second);
    target.required = true;
    const f = form(first,add,value=>native({action:'dashboard',command,value,target:target.value.trim()}));
    f.insertBefore(target,f.lastChild);
    return f;
}
const add = t('Добавить','Add'), remove = t('Удалить','Remove');
const link = t('Вставьте ссылку HTTPS','Paste an HTTPS link');
const confirmRemove = (name,fn) => button(remove,()=>confirm(remove+' «'+name+'»?') && fn());
function catalogue(items,kind,value,query) {
    const search = el('input');
    search.type = 'search';
    search.placeholder = t('Найти по названию или категории','Search names and categories');
    search.setAttribute('aria-label',search.placeholder);
    search.value = query;
    const list = el('div');
    function filter() {
        const q = search.value.toLowerCase().trim();
        const matches = items.filter(x => [x.name,x.group,x.detail].join(' ').toLowerCase().includes(q));
        list.replaceChildren();
        const groups = new Map();
        for (const item of matches) {
            const group = item.group || pages.scripts[0];
            if (!groups.has(group)) {
                const c = card();
                groups.set(group,c);
                list.append(heading(group),c);
            }
            const controls = [toggle(item.name,item.enabled,on => call(kind,item.id,on))];
            if (item.custom) controls.unshift(confirmRemove(item.name,()=>call(kind === 'filter'?'removeFilter':'removeScript',item.id)));
            groups.get(group).append(row(item.name,item.detail,...controls));
        }
        if (!matches.length) list.append(el('p',t('Нет совпадений','No results')));
    }
    search.oninput = filter;
    filter();
    content.append(card(form(link,add,url=>call(kind === 'filter'?'addFilter':'addScript',url),value)),search,list);
}
async function render(value,query,epoch) {
    const s = state;
    const engines = entries => Object.fromEntries(entries.map(e=>[e.id,e.name]));
    if (page === 'filters') {
        const apply = button(s.busy?t('Применение…','Applying…'):t('Применить фильтры','Apply filters'),()=>call('apply'),true);
        apply.disabled = s.busy;
        $('#actions').append(apply);
        if (s.first) notice(t('Включите оба расширения SafeGuard в Safari, выберите списки и нажмите «Применить фильтры».','Enable both SafeGuard extensions in Safari, choose lists and click Apply filters.'));
        else if (s.failed) notice(t('Не все изменения применены. Проверьте списки и повторите попытку.','Some changes failed. Check your lists and retry.'),true);
        else if (s.pending && !s.busy) notice(t('Изменения списков ещё не применены.','List changes have not been applied yet.'));
        content.append(card(row(s.paused?t('Защита приостановлена','Protection paused'):t('Блокировка включена','Blocking enabled'),
            t('Выбрано списков','Selected lists')+' · '+s.filters.filter(f=>f.enabled).length,
            button(s.paused?t('Возобновить','Resume'):t('Пауза','Pause'),()=>call('pause','',!s.paused))),
            row(t('Расширения Safari','Safari extensions'),'',button(t('Открыть настройки Safari','Open Safari settings'),()=>call('safari')))));
        if (s.first) content.append(card(row(t('Первоначальная настройка','First setup'),'',button(t('Выбрать рекомендуемые списки','Select recommended lists'),()=>call('recommended')))));
        catalogue(s.filters,'filter',value,query);
    } else if (page === 'protection') {
        content.append(card(sw(t('Фильтрация содержимого','Content filtering'),'content'),
            sw(t('Скрывать рекламные блоки','Cosmetic filtering'),'cosmetic'),
            sw(t('Общие правила скрытия','Generic rules'),'generic'),
            sw(t('Пользовательские скрипты и стили','Userscripts and styles'),'userscripts'),
            sw(t('Скрытие элементов','Element zapper'),'zapper'),
            sw(t('Блокировать автовоспроизведение','Block autoplay'),'autoplay'),
            sw('Global Privacy Control','gpc')));
        if (s.pending) $('#actions').append(button(t('Применить фильтры','Apply filters'),()=>call('apply'),true));
    } else if (page === 'scripts') {
        catalogue(s.scripts,'script',value,query);
    } else if (page === 'websites') {
        const site = (host,disabled) => {
            const name = normalizeHost(host);
            if (!name) throw Error(t('Укажите домен сайта','Enter a domain name'));
            return native({action:'setSiteDisabledState',host:name,disabled});
        };
        content.append(heading(t('Не блокировать на этих сайтах','Disable blocking on these sites')),
            card(form('example.org',add,v=>site(v,true),value),...s.sites.map(host=>row(host,'',button(remove,()=>site(host,false))))));
        content.append(heading(t('Перенаправления','Redirects')),card(
            pair(t('Регулярное выражение','Regular expression'),t('Адрес назначения','Destination'),'addRedirect'),
            ...s.redirects.map(r=>row(r.pattern,r.target,confirmRemove(r.pattern,()=>call('removeRedirect',r.id)),toggle(r.pattern,r.enabled,v=>call('redirect',r.id))))));
    } else if (page === 'privacy') {
        const p = await loadPrivacy();
        if (epoch !== generation) return;
        const names = {normal:t('Обычный','Standard'),private:t('Приватный','Private'),max:t('Максимальный','Maximum'),custom:t('Свой','Custom')};
        const labels = {webrtc:t('Скрывать IP в WebRTC','Hide IP in WebRTC'),fingerprint:t('Защита от цифрового отпечатка','Fingerprint protection'),referer:t('Скрывать источник перехода','Hide cross-site referrer'),httpsOnly:t('Только HTTPS','HTTPS only'),warnings:t('Предупреждать об опасных сайтах','Warn about unsafe sites'),notifications:t('Блокировать запросы уведомлений','Block notification prompts'),cookies:t('Удалять cookie после закрытия сайта','Clear cookies after closing a site')};
        content.append(card(row(t('Профиль','Profile'),'',select('Profile',names,p.profile,v=>savePrivacy(withProfile(p,v)))),
            ...Object.entries(labels).map(([k,name])=>row(name,'',toggle(name,p[k],v=>savePrivacy(withSwitch(p,k,v)))))));
    } else if (page === 'search') {
        const choices = {'':t('Как в Safari','Safari default'),...engines(s.engines)};
        if (s.engine === 'custom') choices.custom = t('Свой адрес','Custom');
        content.append(card(pick(t('Поисковая система','Search engine'),'engine',choices),
            form('https://example.org/search?q=%s',t('Использовать','Use template'),v=>call('template',v),s.template),
            sw(t('Команды поиска','Search shortcuts'),'bangs','!yt · !w · !g · !ddg')));
        content.append(heading(t('Свои команды','Custom shortcuts')),card(pair('!wiki','https://example.org/?q=%s','addBang'),
            ...s.customBangs.map(b=>row(b.trigger,b.target,confirmRemove(b.trigger,()=>call('removeBang',b.id))))));
        const builtins = el('details');
        builtins.append(el('summary',t('Встроенные команды','Built-in shortcuts')),
            card(...(s.builtins || []).map(b=>row('!'+b.trigger,b.name,toggle(b.trigger,b.enabled,on=>call('builtin',b.trigger,on))))));
        content.append(builtins);
    } else if (page === 'network') {
        const dns = await call('network');
        if (epoch !== generation) return;
        content.append(card(row('DNS over HTTPS',dns.message || (dns.enabled?t('Включён','Enabled'):t('Выключен','Disabled')),
            select('DNS',{'':t('Системный','System'),...engines(dns.providers)},dns.installed?dns.provider:'',v=>call('dns',v)))));
    } else if (page === 'media') {
        content.append(card(pick(t('Формат аудио','Audio format'),'audio',{m4a:'M4A',mp3:'MP3'}),
            pick(t('Качество видео','Video quality'),'video',{best:t('Лучшее','Best'),p2160:'2160p',p1080:'1080p',p720:'720p'}),
            sw(t('Добавлять в Музыку','Add to Music'),'music'),
            form(t('Плейлист','Playlist'),t('Сохранить плейлист','Save playlist'),v=>call('playlist',v),s.playlist),
            sw(t('Уведомлять о завершении','Notify when finished'),'notify'),
            row(t('Папка загрузок','Download folder'),s.folder||t('По умолчанию','Default'),
                button(t('Выбрать…','Choose…'),()=>call('folder')),button(t('Сбросить','Reset'),()=>call('defaultFolder'))),
            row(t('Инструменты загрузки','Download tools'),'yt-dlp · ffmpeg · deno',button(t('Обновить','Update'),()=>call('tools')))));
    } else if (page === 'downloads') {
        const format = select(t('Формат','Format'),{video:t('Видео','Video'),audio:t('Аудио','Audio')},'video');
        const f = form(link,t('Скачать','Download'),url=>native({action:'dashboard',command:'startMedia',value:url,kind:format.value}));
        f.prepend(format);
        const jobs = el('div');
        content.append(card(f),jobs);
        $('#actions').append(button(t('Очистить завершённые','Clear finished'),()=>call('clear')));
        async function refresh() {
            if (document.hidden) return;
            const result = await call('jobs');
            if (epoch !== generation || saving) return;
            const names = {queued:'В очереди',preparingTools:'Подготовка',downloading:'Загружается',converting:'Конвертация',addingToMusic:'Добавление в Музыку',finished:'Готово',failed:'Ошибка',cancelled:'Отменено'};
            const retryIDs = new Set(result.youtubeRetryIDs || []);
            const rows = result.jobs.map(job=>{
                const key = job.state === 'finished'?'reveal':['failed','cancelled'].includes(job.state)?'retry':'cancel';
                const action = {reveal:t('Показать','Show in Finder'),retry:t('Повторить','Retry'),cancel:t('Отменить','Cancel')}[key];
                const status = (ru?names[job.state]:job.state) + (job.progress!=null?' · '+Math.round(job.progress*100)+'%':'');
                if (retryIDs.has(job.id)) return youtubeRetryRow(job, result.hasYouTubeFile);
                return row(job.title || job.request.url,job.error || status,button(action,()=>call(key,job.id)));
            });
            if (!rows.length) rows.push(row(t('Пока нет загрузок','No downloads yet'),''));
            if (result.hasYouTubeFile) rows.unshift(row(t('Автоповтор YouTube','YouTube automatic retry'),
                t('При запросе подтверждения повторить загрузку один раз с сохранённым файлом.','If verification is required, retry once with the saved file.'),
                toggle(t('Автоповтор YouTube','YouTube automatic retry'),result.autoYouTubeRetry,on=>call('autoYouTubeRetry','',on)),
                button(t('Забыть файл','Forget file'),()=>call('forgetYouTubeFile'))));
            if (result.serviceError) rows.unshift(row(t('Ошибка','Error'), result.serviceError));
            jobs.replaceChildren(card(...rows));
            timer = setTimeout(()=>refresh().catch(e=>notice(e.message,true)),2500);
        }
        await refresh();
    } else {
        const hours = Object.fromEntries([1,2,4,6,12,24,48,72,168].map(h=>[h,h+t(' ч',' h')]));
        content.append(card(pick(t('Оформление','Appearance'),'appearance',{system:t('Системное','System'),light:t('Светлое','Light'),dark:t('Тёмное','Dark')}),
            sw(t('Счётчик на кнопке Safari','Safari toolbar count'),'count',t('Safari считает совпадения правил, включая повторные запросы.','Safari counts rule matches, including repeated requests.'))),
            heading(t('Обновления','Updates')),card(
            sw(t('Фоновое обновление','Background updates'),'agent'),
            sw(t('Списки фильтров','Filter lists'),'filtersAuto'),sw(pages.scripts[0],'scriptsAuto'),
            pick(t('Интервал','Interval'),'interval',hours),sw(t('Автообновление SafeGuard','Update SafeGuard automatically'),'appAuto'),
            row('SafeGuard',s.version,button(t('Проверить обновления','Check for updates'),()=>call('update')))),
            heading(t('Резервная копия','Backup')),card(row(t('Настройки и списки','Settings and lists'),'',
                button(t('Экспорт…','Export…'),()=>call('backup')),
                button(t('Восстановить…','Restore…'),()=>confirm(t('Заменить настройки данными из файла?','Replace your settings with the selected backup?')) && call('restore')))),
            card(row(t('Расширения Safari','Safari extensions'),'',button(t('Открыть','Open'),()=>call('safari')))));
    }
}
async function load(preserve = false) {
    const epoch = ++generation;
    clearTimeout(timer);
    const [key,params] = location.hash.slice(1).split('?');
    page = Object.hasOwn(pages,key) ? key : ({general:'settings',updates:'settings',backup:'settings',advanced:'settings'}[key] || 'filters');
    if (!Object.hasOwn(pages,page)) page = 'filters';
    const query = preserve ? $('input[type=search]')?.value || '' : '';
    const y = preserve ? scrollY : 0;
    const draft = preserve && page === 'filters' && state?.busy ? $('form input')?.value : '';
    for (const a of document.querySelectorAll('nav a')) {
        if (a.hash === '#'+page) a.setAttribute('aria-current','page');
        else a.removeAttribute('aria-current');
    }
    $('h1').textContent = pages[page][0];
    document.title = pages[page][0]+' · SafeGuard';
    content.setAttribute('aria-busy','true');
    if (!preserve) content.replaceChildren(el('progress'));
    $('#actions').replaceChildren();
    notice();
    try {
        const result = await call('state');
        if (epoch !== generation) return;
        state = result;
        document.documentElement.style.colorScheme = ['light','dark'].includes(state.appearance) ? state.appearance : 'light dark';
        $('#version').textContent = 'SafeGuard '+state.version;
        content.replaceChildren();
        await render(preserve?draft:new URLSearchParams(params).get('value') || '',query,epoch);
        if (epoch !== generation) return;
        scrollTo(0,y);
        if (!document.hidden && page === 'filters' && state.busy) timer = setTimeout(()=>load(true),1800);
    } catch (error) {
        if (epoch !== generation) return;
        notice(error.message,true);
        content.replaceChildren(button(t('Повторить','Retry'),()=>{}));
    } finally { if (epoch === generation) content.setAttribute('aria-busy','false'); }
}
function youtubeRetryRow(job, saved) {
    const controls = [];
    if (saved) controls.push(button(t('Повторить с файлом','Retry with saved file'),()=>call('retrySavedYouTube',job.id),true));
    controls.push(button(t('Повторить','Retry'),()=>call('retry',job.id)));
    const detail = /HTTP Error 403: Forbidden/i.test(job.error || '')
        ? t('YouTube отказал в доступе к файлу (403).','YouTube refused the file request (403).')
        : job.usedYouTubeSession
        ? t('Загрузка с сохранённой сессией не удалась.','Download failed with the saved session.')
        : t('YouTube требует подтверждения. Загрузчик не использует ваш вход в Safari.','YouTube requires verification. The downloader does not use your Safari sign-in.');
    return row(job.title || job.request.url, detail, ...controls);
}
window.addEventListener('hashchange',()=>load());
document.addEventListener('visibilitychange',()=>{
    if (page === 'downloads') {
        if (!document.hidden && !saving) {
            const url = $('form input')?.value || '';
            const kind = $('form select')?.value || 'video';
            load(true).then(()=>{
                if (page === 'downloads' && $('form input')) {
                    $('form input').value = url;
                    $('form select').value = kind;
                }
            });
        }
        return;
    }
    if (document.hidden) clearTimeout(timer);
    else if (!saving && page === 'filters') load(true);
});
load();
