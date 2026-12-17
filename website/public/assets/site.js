'use strict';
const one = (selector) => document.querySelector(selector);
const all = (selector) => document.querySelectorAll(selector);
const root = document.documentElement;
const normalClick = (event) =>
    !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey && event.button === 0;
root.classList.add('enhanced');

one('.theme-toggle').addEventListener('click', () => {
    root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
    try {
        localStorage.setItem('phrust-theme', root.dataset.theme);
    } catch {}
});

const menu = one('.mobile-menu');
function setMenu(open) {
    menu.setAttribute('aria-expanded', String(open));
    one('#navigation').classList.toggle('open', open);
}
menu.addEventListener('click', () => setMenu(menu.getAttribute('aria-expanded') === 'false'));
document.addEventListener('click', (event) => {
    if (!event.target.closest('.site-header')) setMenu(false);
});
const guideIndex = one('.guide-index details');
if (guideIndex) {
    const mobile = matchMedia('(max-width: 860px)');
    guideIndex.open = !mobile.matches;
    mobile.addEventListener('change', () => {
        guideIndex.open = !mobile.matches;
    });
    const links = all('.outline a[href^="#"]');
    function currentSection() {
        let active = links[0];
        for (const link of links) {
            if (one(link.hash).getBoundingClientRect().top <= 90) active = link;
        }
        links.forEach((link) => link.classList.toggle('active', link === active));
    }
    currentSection();
    window.addEventListener('scroll', currentSection, { passive: true });
}

// Links already point to complete server-rendered pages. Switch the existing
// panels in place and keep the selection shareable when scripting is on.
const selectors = all('[data-framework], [data-metric], [data-setup]');
function updatePanels() {
    const params = new URLSearchParams(location.search);
    const chosen = {};
    for (const field of ['framework', 'metric', 'setup']) {
        const links = Array.from(all('[data-' + field + ']'));
        if (!links.length) continue;
        const value = params.get(field);
        chosen[field] = links.some((a) => a.dataset[field] === value) ? value : links[0].dataset[field];
        for (const link of links) {
            if (link.dataset[field] === chosen[field]) link.setAttribute('aria-current', 'true');
            else link.removeAttribute('aria-current');
        }
    }
    for (const link of selectors) {
        const url = new URL(link.href);
        for (const [field, value] of Object.entries(chosen)) {
            url.searchParams.set(field, link.dataset[field] || value);
        }
        link.href = url.href;
    }
    all('[data-chart]').forEach((node) => (node.hidden = node.dataset.chart !== chosen.framework));
    all('[data-route]').forEach((node) => (node.hidden = node.dataset.route !== chosen.framework));
    all('[data-example]').forEach((node) => (node.hidden = node.dataset.example !== chosen.setup));
    all('[data-unit]').forEach(
        (node) => (node.hidden = node.dataset.unit !== (chosen.metric || 'rps')),
    );
    if (one('#direction'))
        one('#direction').textContent = one('[data-metric][aria-current]').dataset.caption;
    if (one('.bench-preview'))
        one('.bench-preview .inline-link').href = '/benchmarks?framework=' + chosen.framework;
}
selectors.forEach((link) =>
    link.addEventListener('click', (event) => {
        if (!normalClick(event)) return;
        event.preventDefault();
        if (link.hasAttribute('aria-current')) return;
        const url = new URL(link.href);
        url.hash = '';
        history.pushState(null, '', url);
        updatePanels();
    }),
);
window.addEventListener('popstate', updatePanels);

let toastTimer;
function notify(message) {
    clearTimeout(toastTimer);
    one('#toast').textContent = message;
    toastTimer = setTimeout(() => (one('#toast').textContent = ''), 2000);
}
async function copyText(text) {
    try {
        await navigator.clipboard.writeText(text);
    } catch {
        const field = document.createElement('textarea');
        field.value = text;
        field.style.position = 'fixed';
        field.style.opacity = '0';
        document.body.append(field);
        field.select();
        try {
            if (!document.execCommand('copy')) throw new Error('Copy unavailable');
        } finally {
            field.remove();
        }
    }
}
all('.copy').forEach((button) =>
    button.addEventListener('click', async () => {
        const value = button.dataset.url
            ? new URL(button.dataset.url, location.href).href
            : button.closest('.snippet').querySelector('code').textContent;
        try {
            await copyText(value);
            button.classList.add('copied');
            setTimeout(() => button.classList.remove('copied'), 1800);
            notify(button.dataset.url ? 'URL copied' : 'Copied to clipboard');
        } catch {
            notify('Copy unavailable. Select the text to copy it.');
        }
    }),
);

const dialog = one('#search');
const field = dialog.querySelector('input');
const list = dialog.querySelector('.search-results');
let pending;
async function findPages() {
    pending?.abort();
    pending = new AbortController();
    try {
        const response = await fetch('/search.json?q=' + encodeURIComponent(field.value), {
            signal: pending.signal,
        });
        if (!response.ok) throw new Error('Search unavailable');
        const entries = await response.json();
        list.replaceChildren();
        for (const entry of entries) {
            const link = document.createElement('a');
            link.href = entry.url;
            const name = document.createElement('strong');
            const detail = document.createElement('p');
            name.textContent = entry.title;
            detail.textContent = entry.summary;
            link.append(name, detail);
            list.append(link);
        }
        if (!entries.length) list.textContent = 'No results. Try “workers” or “sessions”.';
        list.scrollTop = 0;
    } catch (error) {
        if (error.name !== 'AbortError') list.textContent = 'Press Enter to search on the full page.';
    }
}
function openSearch() {
    setMenu(false);
    dialog.showModal();
    field.focus();
    field.select();
    findPages();
}
one('.search-open').addEventListener('click', (event) => {
    if (!normalClick(event) || !dialog.showModal) return;
    event.preventDefault();
    openSearch();
});
dialog.querySelector('.dismiss').addEventListener('click', () => dialog.close());
dialog.addEventListener('click', (event) => {
    if (event.target === dialog) dialog.close();
});
field.addEventListener('input', findPages);
window.addEventListener('keydown', (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k' && dialog.showModal) {
        event.preventDefault();
        openSearch();
    }
    if (event.key === 'Escape') setMenu(false);
    if (!dialog.open || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
    event.preventDefault();
    const links = [field, ...list.querySelectorAll('a')];
    const index = links.indexOf(document.activeElement);
    links[(index + (event.key === 'ArrowDown' ? 1 : -1) + links.length) % links.length].focus();
});

// The server renders every point. The slider only reads the existing SVG.
const soak = one('.soak-chart');
if (soak) {
    const slider = one('#soak-time');
    const plot = one('.soak-plot');
    const axis = plot.querySelector('svg').viewBox.baseVal;
    const minuteSamples = soak.hasAttribute('data-top');
    const series = Array.from(soak.querySelectorAll('polyline'), (line) => ({
        points: Array.from(line.points),
        value: soak.querySelector('.soak-legend .' + line.getAttribute('class') + ' b'),
    }));
    function inspect() {
        const x = slider.valueAsNumber;
        const pad = (n) => String(n).padStart(2, '0');
        const phase = x % 10 === 1 ? 'Burst' : x % 10 === 0 ? 'Quiet' : 'Paced';
        const time = minuteSamples
            ? pad(Math.floor(x / 60)) + ':' + pad(x % 60) + ' · ' + phase
            : new Date(x * 1000).toISOString().slice(11, 19);
        one('.soak-marker').style.left = (100 * (x - axis.x) / axis.width) + '%';
        soak.querySelector('output').value = time;
        slider.setAttribute('aria-valuetext', time + ' elapsed');
        for (const { points, value } of series) {
            if (minuteSamples) {
                const point = points[x - slider.min];
                const reading = soak.dataset.top - point.y;
                value.textContent = (reading.toFixed(soak.dataset.places) + ' ' + soak.dataset.suffix).trim();
            } else {
                const point = points.reduce((a, b) => Math.abs(a.x - x) <= Math.abs(b.x - x) ? a : b);
                value.textContent = (12 - point.y / 1024).toFixed(2) + ' MiB';
            }
        }
    }
    slider.hidden = soak.querySelector('small span').hidden = false;
    slider.addEventListener('input', inspect);
    plot.addEventListener('pointermove', (event) => {
        if (event.pointerType !== 'mouse') return;
        const rect = plot.getBoundingClientRect();
        slider.value = axis.x + axis.width * (event.clientX - rect.left) / rect.width;
        inspect();
    });
    inspect();
}
