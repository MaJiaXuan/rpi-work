// Both calls run in the selected page. Bind the native picker to the exact
// document and input that requested it, including across same-URL reloads.
(function ({url, selector, token, image}) {
    if (location.href !== url) return 'changed';
    const key = '__workrpiImageTarget';
    const target = window[key];
    if (image) {
        if (!target || target.token !== token) return 'changed';
        delete window[key];
    }
    let matches;
    try {
        matches = document.querySelectorAll(selector || 'input[type="file" i]');
    } catch { return 'selector'; }
    if (!matches.length) return 'missing';
    if (matches.length !== 1) return 'ambiguous';
    const input = matches[0];
    if (!(input instanceof HTMLInputElement) || input.type !== 'file' || input.webkitdirectory ||
        input.closest(':disabled,[inert],[aria-disabled="true" i]')) return 'unsupported';
    if (!image) {
        window[key] = {token, input};
        return 'ready';
    }
    if (target.input !== input) return 'changed';
    const accept = input.accept.toLowerCase().split(',').map(s => s.trim()).filter(Boolean);
    if (accept.length && !accept.some(s => s === '*/*' || s === 'image/*' || s === image.type ||
        (s.startsWith('.') && image.name.toLowerCase().endsWith(s)))) return 'format';
    try {
        const decoded = atob(image.data);
        const bytes = new Uint8Array(decoded.length);
        for (let i = 0; i < bytes.length; i++) bytes[i] = decoded.charCodeAt(i);
        const file = new File([bytes], image.name, {type: image.type});
        const transfer = new DataTransfer();
        transfer.items.add(file);
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'files').set.call(input, transfer.files);
        if (input.files.length !== 1 || input.files[0].size !== bytes.length) return 'failed';
        input.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
        input.dispatchEvent(new Event('change', {bubbles: true}));
        return 'attached';
    } catch { return 'failed'; }
})
