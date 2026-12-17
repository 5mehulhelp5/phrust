const { chromium } = require('playwright'),
    assert = require('node:assert/strict');
(async () => {
    const browser = await chromium.launch();
    const targets = process.argv.slice(2);
    for (const base of targets.length ? targets : ['http://127.0.0.1:8197']) {
        const context = await browser.newContext({
            permissions: ['clipboard-read', 'clipboard-write'],
        });
        const page = await context.newPage();
        const { routes } = await (await context.request.get(base + '/benchmarks.json')).json();
        const median = (app, key, digits = 0) => routes[app].servers.Phrust.median[key]
            .toLocaleString('en-US', { minimumFractionDigits: digits, maximumFractionDigits: digits });
        page.setDefaultTimeout(3800);
        let errors = [];
        page.on('pageerror', (e) => errors.push(e.message));
        await page.goto(base);
        const click = async (selector) => page.locator(selector).first().click();
        const text = async (selector) => page.locator(selector).first().innerText();
        await click('.quickstart .copy');
        assert.equal(await page.evaluate(() => navigator.clipboard.readText()),
            'curl -fsSL https://phrust.dev/install.sh | sh');
        await click('[data-setup="cli"]');
        await click('.quickstart [data-example="cli"] .copy');
        assert.equal(
            await page.evaluate(() => navigator.clipboard.readText()),
            'phrust init .\nphrust serve --config phrust.toml',
        );
        await click('[data-setup="docker"]');
        await click('[data-framework="laravel"]');
        assert((await text('.chart')).includes(median('laravel', 'rps')));
        await click('.bench-preview a[href="#resources"]');
        assert.equal(await page.locator('#resources table:visible').count(), 3);
        for (const [field, digits] of [['pss_mib', 1], ['cycles_per_request', 0], ['cpu_us', 1]]) {
            const table = page.locator('[data-usage="' + field + '"]');
            assert.deepEqual(await table.locator('thead th').allTextContents(), ['Server', 'Symfony', 'Laravel']);
            for (const [column, app] of ['symfony', 'laravel'].entries()) {
                const servers = routes[app].servers;
                const baseline = servers.FrankenPHP.median[field];
                const saved = 100 * (1 - servers.Phrust.median[field] / baseline);
                assert.equal(await table.locator('tbody tr:first-child td').nth(column).innerText(), median(app, field, digits));
                assert.equal(await table.locator('tfoot td').nth(column).innerText(), saved.toFixed(1) + '%');
            }
        }
        assert.match(await text('.quickstart'), /docker run/);
        await click('.bench-preview .inline-link');
        assert.match(page.url(), /benchmarks\?framework=laravel/);
        await click('[data-metric="p95_ms"]');
        assert((await text('.chart')).includes(median('laravel', 'p95_ms', 3)));
        await click('[data-framework="symfony"]');
        assert((await text('.chart')).includes(median('symfony', 'p95_ms', 3)));
        await page.goBack();
        assert((await text('.chart')).includes(median('laravel', 'p95_ms', 3)));
        assert.match(await text('#rounds'), /Laravel 13/);
        await page.reload();
        assert((await text('.chart')).includes(median('laravel', 'p95_ms', 3)));
        for (const [metric, digits, caption] of [
            ['cycles_per_request', 0, 'Hardware cycles'], ['pss_mib', 1, 'PSS'], ['cpu_us', 1, 'CPU time'],
        ]) {
            await click('[data-metric="' + metric + '"]');
            assert((await text('.chart')).includes(median('laravel', metric, digits)));
            assert((await text('#direction')).includes(caption));
        }
        await click('.lab-spec a[href="/benchmarks/soak"]');
        // The server renders a hidden range input. The deferred script
        // reveals it when the chart is ready to accept keyboard events.
        const slider = page.locator('#soak-time:visible');
        await slider.press('Home');
        assert.equal(await text('.soak-chart output'), '00:00:30');
        assert.equal(await text('.soak-legend .cycle b'), '10.61 MiB');
        await slider.press('End');
        assert.equal(await text('.soak-chart output'), '08:00:00');
        assert.equal(await text('.soak-legend .steady b'), '11.16 MiB');
        assert.equal(await page.locator('#results tbody tr').count(), 14);
        await click('.further a[href="/benchmarks/emcube"]');
        await slider.press('Home');
        assert.equal(await text('#trace output'), '00:01 · Burst');
        assert.equal(await text('.soak-legend .zts b'), '308.32 MiB');
        await click('#trace .metric-tabs a[href*="measure=p95"]');
        await click('#trace .switch a[href*="hours=1"]');
        await slider.press('Home');
        assert.equal(await text('#trace output'), '23:01 · Burst');
        await slider.press('ArrowRight');
        assert.equal(await text('#trace output'), '23:02 · Paced');
        await slider.press('End');
        assert.equal(await text('#trace output'), '24:00 · Quiet');
        assert.equal(await text('.soak-legend .pool b'), '252 ms');
        assert.equal(await text('.soak-legend .zts b'), '244 ms');
        await click('.theme-toggle');
        await page.keyboard.press('Control+k');
        await page.locator('dialog input').fill('phrust_cache_increment');
        await page.locator('dialog a:first-child[href="/docs/storage"]').waitFor();
        await page.keyboard.press('ArrowDown');
        await page.keyboard.press('Enter');
        await page.waitForURL(base + '/docs/storage');
        assert.equal(await page.getAttribute('html', 'data-theme'), 'dark');
        await page.setViewportSize({ width: 390, height: 844 });
        await page.reload();
        await click('.mobile-menu');
        await click('#navigation a[href="/agents"]');
        await click('.resources .copy');
        assert.equal(await page.evaluate(() => navigator.clipboard.readText()), base + '/llms.txt');
        await click('summary');
        await click('.guide-index a[href="/testing"]');
        await page.locator('h1:has-text("Testing Phrust")').waitFor();
        await click('.search-open');
        await page.keyboard.press('Escape');
        assert(!(await page.locator('dialog').isVisible()));
        await click('.mobile-menu');
        await click('#navigation a[href="/compare"]');
        assert.match(await text('h1'), /Phrust vs FrankenPHP/);
        const workers = page.locator('#worker-code .snippet');
        assert.equal(await workers.count(), 2);
        for (const [i, server] of ['phrust', 'frankenphp'].entries()) {
            const worker = workers.nth(i);
            assert.equal(await worker.locator('mark').innerText(), server + '_handle_request');
            await worker.locator('.copy').click();
            assert.equal(await page.evaluate(() => navigator.clipboard.readText()),
                await worker.locator('code').textContent());
        }
        assert.equal(await page.locator('#gallery img').count(), 4);
        await page.locator('#gallery').scrollIntoViewIfNeeded();
        assert(await page.locator('#gallery img').evaluateAll(async images => {
            await Promise.all(images.map(img => img.decode()));
            return images.every(img => img.naturalWidth === 1270 && img.naturalHeight === 760);
        }));
        assert.equal(await page.locator('.worker .running:visible').count(), 4);
        await page.check('#crash');
        assert.equal(await page.locator('.separate .running:visible').count(), 1);
        assert.equal(await page.locator('.shared .stopped:visible').count(), 2);
        await page.uncheck('#crash');
        assert.equal(await page.locator('.worker .running:visible').count(), 4);
        await click('footer a[href="/about"]');
        assert.match(await text('h1'), /Jakub Winkler/);
        assert(await page.locator('.portrait img').first().evaluate(async (img) => {
            await img.decode();
            return img.naturalWidth > 0;
        }));
        await page.goto(base + '/benchmarks/modes');
        assert.match(await text('.mode-title'), /Full-page cache off/);
        assert.equal(await page.locator('[data-mode]').count(), 3);
        await click('.mode-switch a[href*="route=category"]');
        assert.match(await text('.mode-title'), /Magento · Category/);
        await click('.mode-switch a[href*="app=symfony"]');
        await click('.mode-switch a[href*="route=lookup"]');
        await click('.mode-switch a[href*="app=laravel"]');
        assert.match(await text('.mode-title'), /Laravel · HTTP \+ SQL/);
        await click('.mode-samples summary');
        assert.equal(await page.locator('.mode-samples td:visible').count(), 18);
        await page.goto(base + '/docs/amphp');
        assert.match(await text('.guide .experiment-label'), /Experimental/);
        assert.match(await text('.amp-result'), /PLN finishes at 10 ms/);
        await page.uncheck('#amp-overlap');
        assert.match(await text('.amp-result'), /finishes at 25 ms/);
        await click('#worker .copy');
        assert.equal(await page.evaluate(() => navigator.clipboard.readText()), await page.locator('#worker pre code').textContent());
        await page.goto(base + '/activity');
        const month = page.locator('#inspect-month:visible');
        await month.press('Home');
        assert.equal(await month.inputValue(), '0');
        assert.equal(await text('.history-detail output'), await page.locator('.month-value').first().getAttribute('data-month'));
        await month.press('End');
        assert.equal(await month.inputValue(), '24');
        await click('.activity-controls a[href*="range=shared"]');
        await click('.activity-metrics a[href*="measure=merged"]');
        await click('.activity-controls a[href*="view=phrust"]');
        assert.equal(await page.locator('.repo-summary').count(), 1);
        assert.match(await text('.history-content h2'), /Merged PRs/);
        assert(new URL(page.url()).searchParams.get('range') === 'shared');
        await page.goBack();
        assert.equal(await page.locator('.repo-summary').count(), 2);
        for (const path of ['/about', '/', '/compare', '/activity', '/docs/amphp', '/benchmarks/modes', '/docs/configuration', '/benchmarks?metric=cycles_per_request', '/benchmarks/soak', '/benchmarks/emcube']) {
            await page.goto(base + path);
            await page.evaluate(() => document.fonts.ready);
            for (const width of [320, 390, 741, 901, 980, 1111, 1400]) {
                await page.setViewportSize({ width, height: 900 });
                assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), [path, width].join(' '));
            }
        }
        assert.equal(errors.length, 0, errors.join(','));
        await context.close();
        const nojs = await browser.newPage({
            javaScriptEnabled: false,
            viewport: { width: 375, height: 720 },
        });
        nojs.setDefaultTimeout(3000);
        await nojs.goto(base);
        assert.equal(await nojs.locator('#resources table:visible').count(), 3);
        await nojs.click('[data-framework="laravel"]');
        await nojs.click('[data-setup="docker"]');
        assert((await nojs.locator('.chart').innerText()).includes(median('laravel', 'rps')));
        assert.match(await nojs.locator('.quickstart').innerText(), /docker run/);
        await nojs.click('#navigation a[href="/benchmarks"]');
        await nojs.click('[data-metric="p99_ms"]');
        assert((await nojs.locator('.chart').innerText()).includes(median('symfony', 'p99_ms', 3)));
        await nojs.click('[data-metric="cycles_per_request"]');
        assert((await nojs.locator('.chart').innerText()).includes(median('symfony', 'cycles_per_request')));
        await nojs.click('.soak-preview a');
        assert.equal(await nojs.locator('.soak-plot polyline').count(), 2);
        assert(await nojs.locator('#soak-time').isHidden());
        assert.match(await nojs.locator('#results').innerText(), /42,064,938/);
        await nojs.click('.further a[href="/benchmarks/emcube"]');
        await nojs.click('#trace .metric-tabs a[href*="measure=recycles"]');
        assert.equal(await nojs.locator('.soak-legend .pool b').innerText(), '630');
        assert(await nojs.locator('#soak-time').isHidden());
        await nojs.goto(base + '/benchmarks/modes');
        await nojs.click('.mode-switch a[href*="app=symfony"]');
        await nojs.click('.mode-switch a[href*="route=lookup"]');
        assert.equal(await nojs.locator('[data-mode]').count(), 6);
        assert.match(await nojs.locator('.mode-title').innerText(), /AMPHP experimental/);
        await nojs.click('#navigation a[href="/docs"]');
        await nojs.click('.guide-index a[href="/docs/amphp"]');
        await nojs.uncheck('#amp-overlap');
        assert.match(await nojs.locator('.amp-result').innerText(), /finishes at 25 ms/);
        await nojs.click('.guide-index a[href="/docs/workers"]');
        assert.match(await nojs.locator('h1').innerText(), /Worker mode/);
        await nojs.click('a[href="/compare#test"]');
        assert.match(await nojs.locator('#test').innerText(), /1 → 1 → 2/);
        assert.equal(await nojs.locator('#worker-code pre').count(), 2);
        await nojs.check('#crash');
        assert.equal(await nojs.locator('.shared .running:visible').count(), 0);
        await nojs.click('#navigation a[href="/about"]');
        assert.match(await nojs.locator('h1').innerText(), /Jakub Winkler/);
        await nojs.click('#navigation a[href="/activity"]');
        await nojs.click('.activity-controls a[href*="range=6m"]');
        await nojs.click('.activity-metrics a[href*="measure=releases"]');
        await nojs.click('.month-table summary');
        assert.equal(await nojs.locator('.month-table tbody tr:visible').count(), 7);
        assert.match(await nojs.locator('.history-content h2').innerText(), /Releases/);
        await nojs.close();
        // Exercise the WebMCP contract on engines with and without a native API.
        const tools = await browser.newPage();
        await tools.addInitScript(() => {
            Object.defineProperty(document, 'modelContext', {
                value: {
                    registerTool(tool, { signal }) {
                        window.registered = tool;
                        if (!(signal instanceof AbortSignal)) throw Error('Missing tool lifetime');
                        return Promise.resolve();
                    },
                },
            });
        });
        await tools.goto(base);
        const result = await tools.evaluate(async () => {
            const tool = window.registered;
            return [tool.name, tool.inputSchema.required, await tool.execute({ query: 'LMDB' })];
        });
        assert.equal(result[0], 'search_phrust');
        assert.deepEqual(result[1], ['query']);
        assert.match(result[2].content[0].text, /\/docs\/storage/);
        await tools.close();
        console.log(
            'Browser navigation, clipboard, chart controls, back, keyboard search, mobile theme and JS-disabled mode passed for',
            base,
        );
    }
    await browser.close();
    const preview = await chromium.launch({
        args: ['--enable-experimental-web-platform-features', '--enable-blink-features=WebMCP'],
    });
    const page = await preview.newPage();
    for (const base of targets.length ? targets : ['http://127.0.0.1:8197']) {
        await page.goto(base);
        const answer = await page.evaluate(async () => {
            const api = document.modelContext;
            const search = (await api.getTools()).find(tool => tool.name === 'search_phrust');
            return api.executeTool(search, { query: 'LMDB' });
        });
        assert.match(answer, /\/docs\/storage/);
        console.log('Chromium WebMCP registered and executed search_phrust for', base);
    }
    await preview.close();
})().catch((err) => {
    console.error(err);
    process.exit(1);
});
