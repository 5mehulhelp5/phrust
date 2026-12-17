// Progressive enhancement. The site and ordinary search work without WebMCP.
(() => {
    const context = [document.modelContext, navigator.modelContext, window.toolManager]
        .find(api => typeof api?.registerTool === 'function');
    if (!context) return;
    const controller = new AbortController();
    window.addEventListener('pagehide', event => {
        if (!event.persisted) controller.abort();
    });
    const properties = {
        description: 'Find Phrust setup, PHP worker, testing and benchmark guides by keyword.',
        inputSchema: {
            type: 'object',
            properties: { query: { type: 'string', minLength: 1, maxLength: 256 } },
            required: ['query'],
            additionalProperties: false,
        },
        annotations: { readOnlyHint: true },
        outputSchema: { type: 'object', properties: { content: { type: 'array', items: { type: 'object' } } } },
    };
    const registration = context.registerTool({
        name: 'search_phrust',
        ...properties,
        naturalLanguageProperties: properties,
        async execute({ query }) {
            if (typeof query !== 'string' || !query.trim() || new TextEncoder().encode(query).length > 256) {
                throw new TypeError('Enter up to 256 bytes of search terms.');
            }
            const result = await fetch('/search.json?' + new URLSearchParams({ q: query }), {
                credentials: 'omit', signal: controller.signal,
            });
            if (!result.ok) throw new Error('Search is unavailable.');
            const hits = await result.json();
            const text = hits.map(page => page.title + ' — ' + new URL(page.url, location.origin).href + '\n' + page.summary).join('\n\n');
            return { content: [{ type: 'text', text: text || 'No matching Phrust pages.' }] };
        },
    }, { signal: controller.signal });
    registration?.catch?.(error => console.warn('WebMCP registration failed', error));
})();
