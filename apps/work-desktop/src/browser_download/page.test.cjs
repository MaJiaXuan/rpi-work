// Run with node --test apps/work-desktop/src/browser_download/page.test.cjs
const test = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const vm = require('node:vm');
const script = readFileSync(join(__dirname, 'page.js'), 'utf8');
const url = 'https://example.test/home';
const chunk = 96 * 1024;
const limit = 4 * 1024 * 1024;

function page(response, href = '/export', selector = 'a') {
    class HTMLAnchorElement {
        href = new URL(href, url).href;
        hasAttribute(name) { return name === 'href'; }
    }
    const events = new EventTarget();
    const anchor = new HTMLAnchorElement();
    const context = vm.createContext({
        window: {}, location: new URL(url), URL, HTMLAnchorElement, AbortController, btoa,
        setTimeout: (fn, ms) => setTimeout(fn, ms).unref(), clearTimeout,
        addEventListener: events.addEventListener.bind(events),
        removeEventListener: events.removeEventListener.bind(events),
        document: {querySelectorAll(s) {
            if (s === '[') throw Error();
            return {a: [anchor], div: [{}], many: [anchor, anchor]}[s] || [];
        }},
        fetch: async (target, options) => {
            context.request = {target, options};
            return response;
        }
    });
    const args = {key: 'job', url, selector, limit, chunk, timeout: 30000};
    const start = vm.runInContext(`${script.trim()}(${JSON.stringify(args)})`, context);
    const poll = offset => vm.runInContext(`window['job']?.(${JSON.stringify(offset)}) ?? 'changed'`, context);
    return {start, poll, context, events};
}

test('requires one HTTP(S) link in the current origin before fetching', () => {
    for (const selector of ['[', 'none', 'many', 'div']) {
        const {start, context} = page(null, '/file', selector);
        assert.equal(start, selector === 'div' ? 'link' : 'selector');
        assert.equal(context.request, undefined);
    }
    for (const href of ['//elsewhere.test/file', 'http://example.test', 'https://user@example.test', 'blob:https://example.test/123', 'data:,file']) {
        const {start, context} = page(null, href);
        assert.equal(start, 'link');
        assert.equal(context.request, undefined);
    }
});

test('synchronous polls reconstruct a binary file up to the exact limit', async () => {
    const expected = Buffer.alloc(limit, 0xed);
    expected[limit - 1] = 0;
    const {start, poll, context} = page(new Response(expected));
    assert.equal(start, 'pending');
    const {target, options} = context.request;
    assert.equal(target, 'https://example.test/export');
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.credentials, 'same-origin');
    assert.equal(options.redirect, 'error');
    await new Promise(setImmediate);
    const chunks = [];
    for (let i = 0; i < limit; i += chunk) {
        const reply = poll(i);
        assert.ok(reply.startsWith('data:') && reply.length < 256 * 1024);
        chunks.push(Buffer.from(reply.slice(5), 'base64'));
    }
    assert.deepEqual(Buffer.concat(chunks), expected);
    assert.equal(poll(limit), `end:${limit}`);
    assert.equal(poll('finish'), 'done');
    assert.equal(poll(0), 'changed');
});

test('rejects bad status, redirects, oversized headers and oversized streams', async () => {
    for (const [response, expected] of [
        [new Response('', {status: 404}), 'failed'],
        [{status: 200, redirected: true}, 'failed'],
        [new Response('', {headers: {'content-length': limit + 1}}), 'large'],
        [new Response(Buffer.alloc(limit + 1)), 'large']
    ]) {
        const {poll, context} = page(response);
        await new Promise(setImmediate);
        assert.equal(poll(0), expected);
        assert.ok(context.request.options.signal.aborted);
        poll('cancel');
    }
});

test('cancel, navigation and pagehide abort and remove the page handle', () => {
    for (const reason of ['cancel', 'navigate', 'pagehide']) {
        const {poll, events, context} = page(new Promise(() => {}));
        if (reason === 'cancel') poll('cancel');
        if (reason === 'navigate') context.location.hash = '#next';
        if (reason === 'pagehide') events.dispatchEvent(new Event('pagehide'));
        assert.equal(poll(0), 'changed');
        assert.ok(context.request.options.signal.aborted);
        assert.equal(context.window.job, undefined);
    }
});
