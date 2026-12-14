(function (input) {
    const error = code => JSON.stringify({error: code});
    const success = status => JSON.stringify({status});
    const interactive = 'a[href],button,input,select,textarea,summary,[role],[tabindex],[contenteditable]:not([contenteditable="false"])';
    const privateText = 'input,textarea,select,option,datalist,script,style,noscript,template,iframe,frame,object,embed,[contenteditable]:not([contenteditable="false" i]),[role="textbox" i],[role="searchbox" i]';
    const hidden = '[hidden],[aria-hidden="true" i],input[type="hidden" i]';
    const viewport = {left: 0, top: 0, right: innerWidth, bottom: innerHeight};
    const styles = new WeakMap();
    const clips = new WeakMap();
    const encoder = new TextEncoder();
    let remainingWork = 24000;

    function style(el) {
        if (!styles.has(el)) styles.set(el, getComputedStyle(el));
        return styles.get(el);
    }
    function intersection(rect, clip) {
        const left = Math.max(rect.left, clip.left), right = Math.min(rect.right, clip.right);
        const top = Math.max(rect.top, clip.top), bottom = Math.min(rect.bottom, clip.bottom);
        return right > left && bottom > top ? {left, right, top, bottom} : null;
    }
    function clipContents(el, clip) {
        if (!clip || el === document.documentElement) return clip;
        const css = style(el);
        if (css.overflowX === 'visible' && css.overflowY === 'visible') return clip;
        const rect = el.getBoundingClientRect();
        return intersection(clip, {
            left: css.overflowX === 'visible' ? -Infinity : rect.left,
            right: css.overflowX === 'visible' ? Infinity : rect.right,
            top: css.overflowY === 'visible' ? -Infinity : rect.top,
            bottom: css.overflowY === 'visible' ? Infinity : rect.bottom,
        });
    }
    // Include the viewport and scrolling/clipping ancestors. DOM boxes alone
    // also include controls outside a scrolled container and transparent trees.
    function ancestorClip(el) {
        if (clips.has(el)) return clips.get(el);
        let clip = viewport;
        for (let p = el; p && clip; p = p.parentElement) {
            if (p !== el && clips.has(p)) {
                const parentClip = clipContents(p, clips.get(p));
                clip = parentClip && intersection(clip, parentClip);
                break;
            }
            if (--remainingWork < 0) return null;
            const css = style(p);
            if (p.matches(hidden) || css.display === 'none' || css.opacity === '0' || css.contentVisibility === 'hidden') {
                clip = null;
            } else if (p !== el) {
                clip = clipContents(p, clip);
            }
        }
        clips.set(el, clip);
        return clip;
    }
    function visibleBox(el) {
        const clip = ancestorClip(el);
        if (!clip || style(el).visibility !== 'visible') return null;
        for (const rect of el.getClientRects()) {
            const box = intersection(rect, clip);
            if (box) return box;
        }
        return null;
    }
    function disabled(el) {
        return Boolean(el.closest(':disabled,[aria-disabled="true" i],[inert]'));
    }
    function pointerPoint(el, box) {
        for (const [x, y] of [[0.5, 0.5], [0.2, 0.2], [0.8, 0.8], [0.2, 0.8], [0.8, 0.2]]) {
            const clientX = box.left + (box.right - box.left) * x;
            const clientY = box.top + (box.bottom - box.top) * y;
            const hit = document.elementFromPoint(clientX, clientY);
            if (hit && el.contains(hit)) return {clientX, clientY};
        }
        return null;
    }
    function bounded(text, max) {
        // JSON returned through the native backend must decode as Unicode in Rust.
        return text.slice(0, max).replace(/[\uD800-\uDFFF]/gu, '\uFFFD');
    }
    function visibleText(root, limit) {
        if (root.closest(privateText) || !ancestorClip(root)) return {text: '', truncated: false};
        let text = '', truncated = false;
        const range = document.createRange();
        function appendNode(node) {
            const el = node.parentElement, clip = clipContents(el, ancestorClip(el));
            const css = style(el);
            if (!clip || css.visibility !== 'visible' || css.fontSize === '0px' || (css.webkitTextSecurity && css.webkitTextSecurity !== 'none')) return;
            let part = '';
            function appendRange(start, end) {
                if (start === end || truncated) return;
                if (--remainingWork < 0) { truncated = true; return; }
                range.setStart(node, start);
                range.setEnd(node, end);
                const rect = range.getBoundingClientRect();
                const box = intersection(rect, clip);
                if (!box) return;
                if (end - start > 1 && (rect.left < clip.left || rect.top < clip.top || rect.right > clip.right || rect.bottom > clip.bottom)) {
                    const mid = start + Math.floor((end - start) / 2);
                    appendRange(start, mid);
                    appendRange(mid, end);
                    return;
                }
                const hit = document.elementFromPoint((box.left + box.right) / 2, (box.top + box.bottom) / 2);
                if (!hit || !hit.contains(el)) return;
                const capacity = limit - text.length - part.length;
                if (end - start > capacity) truncated = true;
                part += node.substringData(start, Math.min(end - start, Math.max(0, capacity)));
            }
            appendRange(0, node.length);
            part = part.replace(/\s+/gu, ' ').trim();
            if (part) text += (text ? ' ' : '') + part;
            if (text.length > limit) truncated = true;
        }
        // Prune form/editor subtrees before touching their text nodes. A
        // textarea's default and a contenteditable's live value are DOM text.
        for (let node = root; node && !truncated;) {
            if (--remainingWork < 0) { truncated = true; break; }
            if (node.nodeType === Node.TEXT_NODE) appendNode(node);
            const descend = node.nodeType === Node.ELEMENT_NODE && !node.matches(privateText) && ancestorClip(node);
            if (descend && node.firstChild) { node = node.firstChild; continue; }
            while (node !== root && !node.nextSibling) node = node.parentNode;
            node = node === root ? null : node.nextSibling;
        }
        return {text: bounded(text, limit), truncated};
    }
    // Positional selectors contain no page-provided attribute values and work
    // even when the document has duplicate IDs or unusual custom element names.
    function selectorFor(el) {
        const parts = [];
        for (let p = el; p.parentElement; p = p.parentElement) {
            let position = 1;
            for (let s = p.previousElementSibling; s; s = s.previousElementSibling) {
                if (--remainingWork < 0) return null;
                position++;
            }
            parts.push(`:nth-child(${position})`);
            if (parts.length > 120) return null;
        }
        const selector = [':root', ...parts.reverse()].join('>');
        return selector.length <= 1024 ? selector : null;
    }
    function roleFor(el) {
        const explicit = el.getAttribute('role');
        if (explicit) return bounded(explicit.split(/\s+/, 1)[0], 64);
        if (el.matches('a[href]')) return 'link';
        if (el.matches('button,summary,input:is([type="button" i],[type="submit" i],[type="reset" i],[type="image" i])')) return 'button';
        if (el instanceof HTMLSelectElement) return el.multiple || el.size > 1 ? 'listbox' : 'combobox';
        if (el instanceof HTMLInputElement) {
            if (['checkbox', 'radio'].includes(el.type)) return el.type;
            if (el.type === 'range') return 'slider';
            if (el.type === 'number') return 'spinbutton';
            if (el.type === 'search') return 'searchbox';
            if (['text', 'url', 'tel', 'email'].includes(el.type)) return 'textbox';
        }
        return el instanceof HTMLTextAreaElement || el.isContentEditable ? 'textbox' : '';
    }
    function offeredOption(option, select) {
        if (disabled(option) || option.closest(hidden)) return false;
        for (let p = option; p !== select && p; p = p.parentElement) {
            const css = style(p);
            if (css.display === 'none' || css.visibility !== 'visible' || css.opacity === '0' || css.contentVisibility === 'hidden') return false;
        }
        return true;
    }
    function selectOptions(select) {
        const options = [];
        let truncated = false;
        for (const option of select.options) {
            if (--remainingWork < 0) { truncated = true; break; }
            if (!offeredOption(option, select)) continue;
            if (options.length === 32) { truncated = true; break; }
            const value = option.value;
            // A partial or Unicode-repaired value cannot select the same option.
            if (value.length > 128 || bounded(value, 128) !== value) { truncated = true; continue; }
            const label = option.label;
            if (label.length > 128) truncated = true;
            options.push({value, label: bounded(label, 128)});
        }
        return {options, options_truncated: truncated};
    }
    function isPassword(el) {
        return el instanceof HTMLInputElement && el.type === 'password';
    }
    function info(el, selector) {
        // Keep page-provided strings out of password metadata, including ARIA labels.
        if (isPassword(el)) return {
            selector, tag: 'input', type: 'password', disabled: disabled(el),
            role: '', label: '', name: '', text: '',
        };
        const label = el.labels?.length ? visibleText(el.labels[0], 160).text : '';
        const references = (el.getAttribute('aria-labelledby') || '').slice(0, 1024).trim().split(/\s+/, 8);
        const labelledBy = references.map(id => id && document.getElementById(id)).filter(Boolean).map(ref => visibleText(ref, 160).text).join(' ').trim();
        const text = visibleText(el, 240).text;
        return {
            ...(el instanceof HTMLInputElement && ['checkbox', 'radio'].includes(el.type) ? {checked: el.checked} : {}),
            ...(el instanceof HTMLSelectElement ? selectOptions(el) : {}),
            selector, tag: bounded(el.localName, 64), role: roleFor(el), label, text,
            name: bounded(labelledBy || el.getAttribute('aria-label') || label || text, 160),
            type: el.matches('input,button,select,textarea') ? el.type : '', disabled: disabled(el),
        };
    }
    function notify(el) {
        el.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
        el.dispatchEvent(new Event('change', {bubbles: true}));
    }
    function focus(el) {
        HTMLElement.prototype.focus.call(el, {preventScroll: true});
        return document.activeElement === el;
    }
    function readOnly(el) {
        return el.readOnly || el.closest('[aria-readonly="true" i]');
    }
    function fill(el) {
        const hasText = Object.prototype.hasOwnProperty.call(input, 'text');
        const protectedCode = () => /(?:one-time-code|cc-csc)/i.test(el.getAttribute('autocomplete') || '');
        if (hasText && typeof input.text !== 'string') return error('unsupported');
        if (readOnly(el) || protectedCode()) return error('unsupported');
        if (isPassword(el)) {
            // Focus handlers can redirect focus or replace, cover or disable the field.
            if (!focus(el) || !isPassword(el) || disabled(el) || readOnly(el)) return error('rejected');
            clips.delete(el);
            const box = visibleBox(el);
            if (!box) return error('visibility');
            if (!pointerPoint(el, box)) return error('covered');
            if (!hasText) return success('awaiting_user_input');
            if (protectedCode()) return error('unsupported');
            if (/[\r\n]/.test(input.text) || (el.maxLength >= 0 && input.text.length > el.maxLength)) return error('rejected');
            // Use the native setter for controlled inputs. Never serialize the field value.
            const value = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
            value.set.call(el, input.text);
            notify(el);
            return value.get.call(el) === input.text ? success('filled') : error('rejected');
        }
        if (!hasText) return error('text_required');
        if (/(?:current-password|new-password)/i.test(el.getAttribute('autocomplete') || '') || (style(el).webkitTextSecurity && style(el).webkitTextSecurity !== 'none')) return error('unsupported');
        let proto;
        if (el instanceof HTMLTextAreaElement) proto = HTMLTextAreaElement.prototype;
        if (el instanceof HTMLInputElement && ['text', 'search', 'email', 'tel', 'url', 'number'].includes(el.type)) proto = HTMLInputElement.prototype;
        if (proto) {
            if (el.maxLength >= 0 && input.text.length > el.maxLength) return error('rejected');
            const probe = el.cloneNode(false);
            probe.value = input.text;
            if (probe.value !== input.text) return error('rejected');
            Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, input.text);
        } else if (el.isContentEditable && !el.parentElement?.isContentEditable) {
            el.textContent = input.text;
        } else return error('unsupported');
        notify(el);
        return (proto ? el.value : el.textContent) === input.text ? success('filled') : error('rejected');
    }
    function actionable(el, synthetic) {
        const box = visibleBox(el);
        if (!box) return {issue: 'visibility'};
        if (!(el instanceof HTMLElement) || el.closest('iframe,frame,object,embed')) return {issue: 'unsupported'};
        if (disabled(el)) return {issue: 'disabled'};
        if (synthetic) {
            const security = style(el).webkitTextSecurity;
            if (isPassword(el) || (el instanceof HTMLInputElement && el.type === 'file') ||
                /(?:current-password|new-password|one-time-code|cc-csc)/i.test(el.getAttribute('autocomplete') || '') ||
                (security && security !== 'none')) return {issue: 'unsupported'};
        }
        const point = pointerPoint(el, box);
        return point ? {point} : {issue: 'covered'};
    }
    function press(el) {
        if (typeof input.key !== 'string' || input.key.length > 40) return error('unsupported');
        const modifiers = input.key.split('+'), code = modifiers.pop();
        if (!['Enter', 'Escape', 'Tab', 'Space', 'Backspace', 'Delete', 'ArrowUp', 'ArrowDown',
            'ArrowLeft', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown'].includes(code) ||
            modifiers.some(m => !['Alt', 'Control', 'Meta', 'Shift'].includes(m)) ||
            new Set(modifiers).size !== modifiers.length) return error('unsupported');
        if (!focus(el)) return error('rejected');
        // A focus handler can change the input type, visibility or disabled state.
        clips.delete(el);
        const {issue} = actionable(el, true);
        if (issue) return error(issue);
        const init = {
            bubbles: true, cancelable: true, composed: true, view: window,
            key: code === 'Space' ? ' ' : code, code,
            altKey: modifiers.includes('Alt'), ctrlKey: modifiers.includes('Control'),
            metaKey: modifiers.includes('Meta'), shiftKey: modifiers.includes('Shift'),
        };
        // Untrusted events only. Do not emulate editing, clicking or submitting.
        el.dispatchEvent(new KeyboardEvent('keydown', init));
        el.dispatchEvent(new KeyboardEvent('keyup', init));
        return success('press_dispatched');
    }
    function hover(el, point) {
        for (const suffix of ['over', 'enter', 'move']) {
            const bubbles = suffix !== 'enter';
            const init = {...point, view: window, bubbles, cancelable: bubbles, composed: bubbles};
            if (typeof PointerEvent === 'function') {
                el.dispatchEvent(new PointerEvent('pointer' + suffix, {
                    ...init, pointerType: 'mouse', isPrimary: true, button: -1,
                }));
            }
            el.dispatchEvent(new MouseEvent('mouse' + suffix, init));
        }
        return success('hover_dispatched');
    }
    function drag(source, start) {
        let matches;
        try { matches = document.querySelectorAll(input.target); }
        catch { return error('selector'); }
        if (matches.length !== 1) return error(matches.length ? 'ambiguous' : 'missing');
        const target = matches[0];
        if (target === source) return error('same_target');
        const end = actionable(target, true);
        if (end.issue) return error(end.issue);
        if (typeof DataTransfer !== 'function' || typeof DragEvent !== 'function') return error('unsupported');
        // Only page handlers populate the shared drag store. Never copy field values.
        const dataTransfer = new DataTransfer();
        const send = (el, type, point) => el.dispatchEvent(new DragEvent(type, {
            ...point, view: window, dataTransfer, bubbles: true, composed: true,
            cancelable: type !== 'dragend' && type !== 'dragleave',
        }));
        if (!send(source, 'dragstart', start)) return error('drag_cancelled');
        try {
            send(source, 'drag', start);
            send(target, 'dragenter', end.point);
            // HTML drop targets opt in by cancelling dragover.
            if (send(target, 'dragover', end.point)) {
                send(target, 'dragleave', end.point);
                return error('drop_refused');
            }
            clips.delete(target);
            const {issue, point} = actionable(target, true);
            if (issue) return error(issue);
            send(target, 'drop', point);
            return success('drag_dispatched');
        } finally {
            send(source, 'dragend', end.point);
        }
    }
    try {
        const synthetic = ['press', 'hover', 'drag'].includes(input.kind);
        if (synthetic && (typeof input.selector !== 'string' ||
            (input.kind === 'drag' && typeof input.target !== 'string'))) return error('selector');
        let matches;
        try { matches = document.querySelectorAll(input.selector ?? (input.kind === 'elements' ? interactive : 'body')); }
        catch { return error('selector'); }
        if (input.kind === 'elements') {
            const elements = [];
            let bytes = 0, truncated = false;
            for (const el of matches) {
                if (--remainingWork < 0) { truncated = true; break; }
                if (!visibleBox(el) || el.parentElement?.closest(privateText)) continue;
                if (elements.length === (input.limit ?? 50)) { truncated = true; break; }
                const selector = selectorFor(el);
                if (!selector) { truncated = true; continue; }
                const row = info(el, selector);
                bytes += encoder.encode(JSON.stringify(row)).length + 1;
                if (bytes > 60 * 1024) { truncated = true; break; }
                elements.push(row);
            }
            return JSON.stringify({status: 'elements', elements, truncated: truncated || remainingWork < 0});
        }
        if (!matches.length) return input.kind === 'wait_for' ? success('waiting') : error('missing');
        if (matches.length !== 1) return error('ambiguous');
        const el = matches[0];
        if (input.kind === 'read_text') {
            if (input.selector && !visibleBox(el)) return error('visibility');
            return JSON.stringify({status: 'text', ...visibleText(el, 8192)});
        }
        if (input.kind === 'wait_for') return success(visibleBox(el) ? 'visible' : 'waiting');
        if (input.kind === 'scroll_into_view') {
            if (el.closest('iframe,frame,object,embed')) return error('unsupported');
            if (!el.getClientRects().length || style(el).visibility !== 'visible') return error('visibility');
            for (let p = el; p; p = p.parentElement) {
                if (--remainingWork < 0 || p.matches(hidden) || style(p).opacity === '0' || style(p).contentVisibility === 'hidden') return error('visibility');
            }
            Element.prototype.scrollIntoView.call(el, {behavior: 'instant', block: 'nearest', inline: 'nearest'});
            return visibleBox(el) ? success('scrolled_into_view') : error('visibility');
        }
        const {issue, point} = actionable(el, synthetic);
        if (issue) return error(issue);
        switch (input.kind) {
            case 'press': return press(el);
            case 'hover': return hover(el, point);
            case 'drag': return drag(el, point);
            case 'click_element':
                HTMLElement.prototype.click.call(el);
                return success('clicked');
            case 'submit': {
                if (!(el instanceof HTMLFormElement)) return error('unsupported');
                const invalid = !el.hasAttribute('novalidate') && el.matches(':invalid');
                HTMLFormElement.prototype.requestSubmit.call(el);
                return invalid ? error('validation') : success('submit_requested');
            }
            case 'focus': return focus(el) ? success('focused') : error('rejected');
            case 'fill': return fill(el);
            case 'select_option': {
                if (!(el instanceof HTMLSelectElement) || el.closest('[aria-readonly="true" i]')) return error('unsupported');
                let option;
                for (const item of el.options) {
                    if (item.value !== input.value) continue;
                    if (option || !offeredOption(item, el)) return error('option');
                    option = item;
                }
                if (!option) return error('option');
                Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(el, input.value);
                notify(el);
                return option.selected && el.selectedOptions.length === 1 ? success('selected') : error('rejected');
            }
            case 'set_checked':
                if (!(el instanceof HTMLInputElement) || !['checkbox', 'radio'].includes(el.type) || el.closest('[aria-readonly="true" i]')) return error('unsupported');
                if (el.checked !== input.checked || el.indeterminate) {
                    if (el.checked !== input.checked && (el.type === 'checkbox' || input.checked)) HTMLElement.prototype.click.call(el);
                    else {
                        el.indeterminate = false;
                        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'checked').set.call(el, input.checked);
                        notify(el);
                    }
                }
                return el.checked === input.checked && !el.indeterminate ? success('checked') : error('rejected');
            default: return error('unsupported');
        }
    } catch { return error('failed'); }
})
