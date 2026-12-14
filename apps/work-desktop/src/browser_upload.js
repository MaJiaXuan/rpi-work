// Bind both calls to the same document and input, including across same-URL reloads.
(function ({url, origin, selector, token, count, picker, files, image}) {
    if (location.href !== url || (origin && (location.origin !== origin || window.origin !== origin))) return 'changed';
    const key = '__workrpiImageTarget';
    const target = window[key];
    if (image) files = [image]; // Older single-image callers.
    if (files) {
        if (!target || target.token !== token || target.document !== document) return 'changed';
        window.removeEventListener('pagehide', target.clear);
        delete window[key];
        if (!Array.isArray(files) || !files.length || (target.count && files.length !== target.count)) return 'changed';
    }
    if (selector != null && (typeof selector !== 'string' || !selector.trim() || selector.length > 1024)) return 'selector';
    let matches;
    try {
        matches = document.querySelectorAll(selector || 'input[type="file" i]');
    } catch { return 'selector'; }
    if (!matches.length) return 'missing';
    if (matches.length !== 1) return 'ambiguous';
    const input = matches[0];
    if (!(input instanceof HTMLInputElement) || input.type !== 'file' || input.hasAttribute('webkitdirectory') ||
        input.closest(':disabled,[inert],[aria-disabled="true" i]')) return 'unsupported';
    if ((files ? files.length : count) > 1 && !input.multiple) return 'multiple';
    if (!files) {
        if (target) window.removeEventListener('pagehide', target.clear);
        const clear = () => { delete window[key]; };
        window.addEventListener('pagehide', clear, {once: true});
        window[key] = {token, document, input, count, selector, clear, multiple: input.multiple, accept: input.accept};
        return picker && input.multiple ? 'ready_multiple' : 'ready';
    }
    if (target.input !== input || target.selector !== selector || target.multiple !== input.multiple ||
        target.accept !== input.accept) return 'changed';
    const accept = input.accept.toLowerCase().split(',').map(s => s.trim()).filter(Boolean);
    if (accept.length && !files.every(file => accept.some(s => s === '*/*' || s === file.type ||
        (s.endsWith('/*') && file.type.startsWith(s.slice(0, -1))) ||
        (s.startsWith('.') && file.name.toLowerCase().endsWith(s))))) return 'format';
    try {
        const transfer = new DataTransfer();
        for (const file of files) {
            const decoded = atob(file.data);
            const bytes = new Uint8Array(decoded.length);
            for (let i = 0; i < bytes.length; i++) bytes[i] = decoded.charCodeAt(i);
            transfer.items.add(new File([bytes], file.name, {type: file.type}));
        }
        if (transfer.files.length !== files.length) return 'failed';
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'files').set.call(input, transfer.files);
        if (input.files.length !== files.length || files.some((file, index) =>
            input.files[index].name !== file.name || input.files[index].size !== transfer.files[index].size)) return 'failed';
        input.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
        input.dispatchEvent(new Event('change', {bubbles: true}));
        return 'attached';
    } catch { return 'failed'; }
})
