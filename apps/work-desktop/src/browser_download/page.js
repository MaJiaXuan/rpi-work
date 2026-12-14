// Both native bridges require a synchronous string. Keep the reader and its
// bounded buffer in this document, accessible only for this operation's key.
(function ({key, url, selector, limit, chunk, timeout}) {
    if (location.href !== url) return 'changed';
    let matches;
    try { matches = document.querySelectorAll(selector); }
    catch { return 'selector'; }
    if (matches.length !== 1) return 'selector';
    const link = matches[0];
    if (!(link instanceof HTMLAnchorElement) || !link.hasAttribute('href')) return 'link';
    let target;
    try { target = new URL(link.href); }
    catch { return 'link'; }
    if (!['http:', 'https:'].includes(target.protocol) || target.origin !== location.origin ||
        !target.href.startsWith(target.origin + '/')) return 'link';

    const controller = new AbortController();
    let status = 'pending', bytes, size = 0;
    const timer = setTimeout(cancel, timeout);
    function cancel() {
        clearTimeout(timer);
        removeEventListener('pagehide', cancel);
        delete window[key];
        controller.abort();
        bytes = null;
    }
    addEventListener('pagehide', cancel, {once: true});
    window[key] = function (offset) {
        if (offset === 'cancel' || location.href !== url) {
            cancel();
            return 'changed';
        }
        if (status !== 'ready') return status;
        if (offset === 'finish') {
            cancel();
            return 'done';
        }
        if (offset === size) return 'end:' + size;
        let binary = '';
        const end = Math.min(offset + chunk, size);
        for (let i = offset; i < end; i += 8192) {
            binary += String.fromCharCode(...bytes.subarray(i, Math.min(i + 8192, end)));
        }
        return 'data:' + btoa(binary);
    };
    async function read() {
        const response = await fetch(target.href, {
            mode: 'same-origin', credentials: 'same-origin', redirect: 'error', signal: controller.signal
        });
        if (response.status !== 200 || response.redirected || !response.body) return 'failed';
        if (Number(response.headers.get('content-length')) > limit) return 'large';
        const reader = response.body.getReader();
        bytes = new Uint8Array(limit);
        for (;;) {
            const {done, value} = await reader.read();
            if (done) return 'ready';
            if (value.byteLength > limit - size) return 'large';
            bytes.set(value, size);
            size += value.byteLength;
        }
    }
    read().catch(() => 'failed').then(result => {
        status = result;
        if (result !== 'ready') controller.abort();
    });
    return 'pending';
})
