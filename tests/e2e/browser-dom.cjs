// Run with node tests/e2e/browser-dom.cjs. Set CHROME_PATH on Linux or Windows.
const assert = require('node:assert/strict');
const {execFileSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {pathToFileURL} = require('node:url');
const operation = fs.readFileSync(path.join(__dirname, '../../apps/work-desktop/src/browser_dom.js'), 'utf8');

const upload = fs.readFileSync(path.join(__dirname, '../../apps/work-desktop/src/browser_upload.js'), 'utf8');
function exercise(run, upload) {
    const $ = selector => document.querySelector(selector);
    const dom = (kind, selector, args) => JSON.parse(run({kind, selector, ...args}));
    function equal(actual, expected, issue) {
        if (actual !== expected) throw new Error(issue);
    }
    const list = dom('elements');
    equal(list.status, 'elements', 'elements response');
    const account = list.elements.find(row => $(row.selector) === $('#field'));
    equal(account.name, 'Account', 'field name');
    equal(account.label, 'Account', 'field label');
    equal(account.type, 'text', 'field type');
    equal(account.role, 'textbox', 'implicit role');
    equal(list.elements.some(row => $(row.selector) === $('#offscreen')), false, 'offscreen element omitted');
    equal(list.elements.some(row => $(row.selector) === $('#hidden')), false, 'hidden element omitted');
    equal(dom('elements', 'h1').elements[0].text, 'Browser form', 'custom selector');
    equal(dom('elements', undefined, {limit: 1}).truncated, true, 'element cap');
    const pageText = dom('read_text');
    equal(pageText.status, 'text', 'text response');
    equal(pageText.text.includes('Browser form'), true, 'visible text');
    equal((JSON.stringify(list) + pageText.text).includes('PRIVATE'), false, 'masked and clipped data excluded');
    equal(dom('read_text', '#editor').text, '', 'editor value excluded');
    equal(dom('fill', '#editor', {text: '<b>plain</b>'}).status, 'filled', 'editable fill');
    equal($('#editor').children.length, 0, 'editable fill inserts plain text');
    equal(dom('read_text', '#editor').text, '', 'edited text stays private');
    equal(dom('read_text', '.action').error, 'ambiguous', 'ambiguous text request');
    equal(dom('focus', account.selector).status, 'focused', 'reusable selector');
    equal(document.activeElement, $('#field'), 'focus state');
    const keys = [];
    $('#field').onkeydown = e => keys.push([e.key, e.shiftKey, e.isTrusted]);
    equal(dom('press', '#field', {key:'Shift+Tab'}).status, 'press_dispatched', 'key result');
    equal(JSON.stringify(keys), '[["Tab",true,false]]', 'key details');
    equal(dom('press', '#field', {key:'Control+v'}).error, 'unsupported', 'reject paste');
    for (const selector of ['#masked', '#otp', '#file']) {
        equal(dom('press', selector, {key:'Enter'}).error, 'unsupported', 'protected keys');
    }
    let hovered = false, dropped = false;
    $('#action').onmouseenter = () => { hovered = true; };
    equal(dom('hover', '#action').status, 'hover_dispatched', 'hover result');
    equal(hovered, true, 'hover listener');
    equal(dom('hover', '#covered').error, 'covered', 'covered hover');
    equal(dom('drag', '#action', {target:'#field'}).error, 'drop_refused', 'drop opt-in');
    $('#field').ondragover = e => e.preventDefault();
    $('#field').ondrop = () => { dropped = true; };
    equal(dom('drag', '#action', {target:'#field'}).status, 'drag_dispatched', 'drag result');
    equal(dropped, true, 'drop listener');
    let events = '';
    $('#field').oninput = () => events += 'i';
    $('#field').onchange = () => events += 'c';
    const unusual = '\'");window.bad=true;//\\é';
    equal(dom('fill', '#field', {text: unusual}).status, 'filled', 'fill');
    equal($('#field').value, unusual, 'fill preserves punctuation');
    equal(dom('fill', '#field', {text: ''}).status, 'filled', 'empty fill');
    equal($('#field').value, '', 'empty field');
    equal(events, 'icic', 'input/change events');
    for (const id of ['#file', '#readonly', '#otp']) {
        equal(dom('fill', id, {text: 'delta'}).error, 'unsupported', 'protected fill ' + id);
    }
    const file = $('#file');
    const target = {url: location.href, token: 'unique'};
    const image = {name: '头像.png', type: 'image/png', data: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='};
    const attach = () => upload({...target, image});
    equal(upload({...target, selector: 'bad['}), 'selector', 'invalid upload selector');
    equal(upload({...target, selector: '#missing'}), 'missing', 'missing file input');
    equal(upload({...target, selector: '#field'}), 'unsupported', 'ordinary input');
    equal(attach(), 'changed', 'no upload before selection');
    const replacement = file.cloneNode();
    file.after(replacement);
    equal(upload(target), 'ambiguous', 'multiple upload fields');
    replacement.remove();
    file.disabled = true;
    equal(upload(target), 'unsupported', 'disabled file input');
    file.disabled = false;
    equal(upload(target), 'ready', 'prepare image upload');
    file.replaceWith(replacement);
    equal(attach(), 'changed', 'replaced file control');
    replacement.replaceWith(file);
    file.accept = 'image/jpeg';
    equal(upload(target), 'ready', 'prepare restrictive field');
    equal(attach(), 'format', 'incompatible image type');
    file.accept = 'image/*';
    const fileEvents = [];
    for (const type of ['input', 'change']) file.addEventListener(type, () => fileEvents.push(type));
    equal(upload(target), 'ready', 'valid upload target');
    equal(upload({...target, url: 'https://elsewhere.invalid/', image}), 'changed', 'different URL');
    equal(file.files.length, 0, 'rejected uploads leave the input untouched');
    equal(attach(), 'attached', 'image selected');
    equal(file.files[0].name, image.name, 'image name');
    equal(file.files[0].type, image.type, 'image MIME');
    equal(file.files[0].size, atob(image.data).length, 'image size');
    equal(fileEvents.join(','), 'input,change', 'upload event order');
    equal(attach(), 'changed', 'cannot reuse selection');
    equal(JSON.stringify(dom('elements', '#file')).includes(image.name), false, 'file name stays private');
    file.value = '';
    equal('value' in account, false, 'ordinary input value omitted');
    for (const id of ['#field', '#editor', '#action']) {
        equal(dom('fill', id).error, 'text_required', 'missing ordinary text ' + id);
    }
    equal(dom('fill', '#otp').error, 'unsupported', 'no local entry for verification codes');
    const masked = $('#masked');
    const localEvents = [];
    for (const type of ['input', 'change', 'click', 'submit']) {
        $('#login').addEventListener(type, event => { event.preventDefault(); localEvents.push(type); });
    }
    // Catch reads even when the value would not have appeared in the reply.
    Object.defineProperty(masked, 'value', {configurable: true,
        get() { localEvents.push('read'); }, set() { localEvents.push('write'); }});
    const row = dom('elements', '#masked').elements[0];
    equal(row.type, 'password', 'password field discoverable');
    equal('value' in row, false, 'password value omitted');
    equal(JSON.stringify(row).includes('PRIVATE'), false, 'password metadata private');
    equal(dom('read_text', row.selector).text, '', 'password text private');
    equal(dom('fill', row.selector, {text: null}).error, 'unsupported', 'null is not a string');
    equal(dom('fill', '#masked, #field').error, 'ambiguous', 'unique selector required');
    for (const [attribute, error] of [['readonly', 'unsupported'], ['aria-readonly', 'unsupported'], ['disabled', 'disabled'], ['inert', 'disabled'], ['hidden', 'visibility']]) {
        masked.setAttribute(attribute, 'true');
        equal(dom('fill', row.selector).error, error, 'protected password ' + attribute);
        equal(dom('fill', row.selector, {text: unusual}).error, error, 'protected write ' + attribute);
        masked.removeAttribute(attribute);
    }
    masked.style.pointerEvents = 'none';
    equal(dom('fill', row.selector).error, 'covered', 'password must receive pointer events');
    equal(dom('fill', row.selector, {text: unusual}).error, 'covered', 'covered write');
    masked.style.pointerEvents = '';
    equal(document.activeElement, $('#field'), 'invalid fill preserved focus');
    // Headless tabs can update activeElement without firing window-dependent focus events.
    const nativeFocus = HTMLElement.prototype.focus;
    try {
        HTMLElement.prototype.focus = () => nativeFocus.call($('#field'));
        equal(dom('fill', row.selector).error, 'rejected', 'redirected focus rejected');
        equal(dom('fill', row.selector, {text: unusual}).error, 'rejected', 'redirected write rejected');
        HTMLElement.prototype.focus = function () {
            nativeFocus.call(this);
            this.style.opacity = '0';
        };
        equal(dom('fill', row.selector).error, 'visibility', 'field hidden during focus');
    } finally {
        HTMLElement.prototype.focus = nativeFocus;
        masked.style.opacity = '';
    }
    $('#field').focus();
    const manual = dom('fill', row.selector);
    equal(JSON.stringify(manual), '{"status":"awaiting_user_input"}', 'only report pending local input');
    equal(document.activeElement, masked, 'local entry focused password');
    equal(dom('focus', row.selector).status, 'focused', 'explicit focus remains distinct');
    equal(localEvents.length, 0, 'no value access, clicks, input, changes or submission');
    delete masked.value;
    equal(masked.value, 'PRIVATE', 'existing value preserved');
    masked.maxLength = 3;
    equal(dom('fill', row.selector, {text: unusual}).error, 'rejected', 'length limit');
    masked.removeAttribute('maxlength');
    equal(dom('fill', row.selector, {text: 'a\nb'}).error, 'rejected', 'prevent newline stripping');
    for (const code of ['one-time-code', 'cc-csc']) {
        masked.autocomplete = code;
        equal(dom('fill', row.selector, {text: unusual}).error, 'unsupported', 'protected code ' + code);
    }
    equal(masked.value, 'PRIVATE', 'refused writes preserved existing value');
    for (const kind of ['current-password', 'new-password']) {
        masked.autocomplete = kind;
        localEvents.length = 0;
        const text = '测试' + unusual;
        const result = dom('fill', row.selector, {text});
        equal(JSON.stringify(result), '{"status":"filled"}', 'write returns only status');
        equal(masked.value, text, 'exact masked write');
        equal(dom('read_text', row.selector).text, '', 'written value excluded from page text');
        equal(JSON.stringify(dom('elements', row.selector)).includes('测试'), false, 'written value excluded from metadata');
        equal(dom('fill', row.selector).status, 'awaiting_user_input', 'manual focus after write');
        equal(masked.value, text, 'manual focus preserved written value');
        equal(dom('fill', row.selector, {text: ''}).status, 'filled', 'clear masked field');
        equal(masked.value, '', 'masked field cleared');
        equal(localEvents.join(','), 'input,change,input,change', 'notify changes without submitting');
    }
    const choice = dom('elements', '#choice').elements[0];
    equal(choice.options.length, 2, 'only offered choices listed');
    equal(choice.options_truncated, false, 'complete option list');
    const second = choice.options.find(option => option.label === 'Second choice');
    equal(dom('select_option', choice.selector, {value: second.value}).status, 'selected', 'select by discovered value');
    equal(dom('elements', '#check').elements[0].checked, false, 'initial checkbox metadata');
    equal(dom('elements', '#radio').elements[0].checked, true, 'radio metadata');
    equal($('#choice').value, 'b', 'selected state');
    equal(dom('select_option', '#choice', {value: 'c'}).error, 'option', 'disabled option');
    equal(dom('set_checked', '#check', {checked: true}).status, 'checked', 'check');
    equal(dom('elements', '#check').elements[0].checked, true, 'checked metadata after change');
    equal($('#check').checked, true, 'checked state');
    equal(dom('set_checked', '#check', {checked: false}).status, 'checked', 'uncheck');
    equal($('#check').checked, false, 'unchecked state');
    let clicks = 0;
    $('#action').onclick = () => clicks++;
    equal(dom('click_element', '#action').status, 'clicked', 'click');
    equal(clicks, 1, 'one click delivered');
    for (const [selector, error] of [['.action', 'ambiguous'], ['#none', 'missing'], ['[', 'selector'], ['#offscreen', 'visibility'], ['#hidden', 'visibility'], ['#disabled', 'disabled'], ['#covered', 'covered']]) {
        equal(dom('click_element', selector).error, error, 'unsafe click ' + selector);
    }
    const mutations = new MutationObserver(() => {});
    mutations.observe(document, {subtree: true, childList: true, characterData: true, attributes: true});
    const scrollBefore = scrollY, focusBefore = document.activeElement;
    for (const selector of ['#later', '#offscreen', '#hidden']) {
        equal(dom('wait_for', selector).status, 'waiting', 'pending probe ' + selector);
    }
    equal(dom('wait_for', '#disabled').status, 'visible', 'visibility independent of interactivity');
    equal(dom('wait_for', '[').error, 'selector', 'invalid wait selector');
    equal(dom('wait_for', '.action').error, 'ambiguous', 'ambiguous wait selector');
    equal(mutations.takeRecords().length, 0, 'wait left DOM untouched');
    equal(scrollY, scrollBefore, 'wait preserved scroll');
    equal(document.activeElement, focusBefore, 'wait preserved focus');
    mutations.disconnect();
    const later = document.createElement('span');
    later.id = 'later'; later.textContent = 'Ready'; document.body.prepend(later);
    equal(dom('wait_for', '#later').status, 'visible', 'probe finds newly rendered element');
    equal(dom('scroll_into_view', '#hidden').error, 'visibility', 'hidden scroll target');
    equal(dom('scroll_into_view', '#offscreen').status, 'scrolled_into_view', 'scroll to offscreen target');
    equal(dom('wait_for', '#offscreen').status, 'visible', 'scrolled target now visible');
    equal(dom('submit', '#form').error, 'visibility', 'offscreen form');
    dom('scroll_into_view', '#form');
    let submits = 0, invalid = 0;
    $('#form').onsubmit = event => { event.preventDefault(); submits++; };
    $('#required').oninvalid = () => invalid++;
    equal(dom('submit', '#form').error, 'validation', 'invalid form');
    equal(invalid, 1, 'native validation ran exactly once');
    equal(submits, 0, 'invalid form did not submit');
    $('#required').value = 'valid';
    equal(dom('submit', '#form').status, 'submit_requested', 'valid form');
    equal(submits, 1, 'cancelable form submit event');
    equal(dom('submit', '#required').error, 'unsupported', 'non-form submission');
    $('#required').value = '';
    $('#form').noValidate = true;
    equal(dom('submit', '#form').status, 'submit_requested', 'honor form novalidate');
    equal(submits, 2, 'novalidate form dispatched once');
    scrollTo(0, 0);
    const longChoice = new Option('L'.repeat(150), 'long label');
    $('#choice').prepend(new Option('too long', 'V'.repeat(150)), longChoice);
    for (let i = 0; i < 40; i++) $('#choice').add(new Option('Label ' + i, 'opt-' + i));
    const limited = dom('elements', '#choice').elements[0];
    equal(limited.options.length, 32, 'bounded options');
    equal(limited.options_truncated, true, 'truncated option metadata');
    equal(limited.options[0].value, 'long label', 'oversize values never partially returned');
    equal(limited.options[0].label.length, 128, 'bounded option label');
    const crowded = document.createElement('div');
    document.body.prepend(crowded);
    const largeSelect = document.createElement('select');
    largeSelect.style.width = '1em';
    for (let i = 0; i < 32; i++) largeSelect.add(new Option('界'.repeat(128), '界'.repeat(125) + i));
    for (let i = 0; i < 5; i++) crowded.append(largeSelect.cloneNode(true));
    const boundedRows = dom('elements', 'div select');
    equal(boundedRows.elements.length > 0, true, 'oversized result retains complete rows');
    equal(boundedRows.truncated, true, 'aggregate metadata budget reported');
    equal(new TextEncoder().encode(JSON.stringify(boundedRows)).length < 64 * 1024, true, 'aggregate DOM readback bound');
    crowded.remove();
    const many = document.createElement('section');
    document.body.prepend(many);
    for (let i = 0; i < 110; i++) many.appendChild(document.createElement('button'));
    equal(dom('elements', 'section button').elements.length, 50, 'default limit');
    equal(dom('elements', 'section button', {limit: 100}).elements.length, 100, 'maximum limit');
}

const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'browser-dom-'));
try {
    const html = path.join(directory, 'fixture.html');
    fs.writeFileSync(html, `<!doctype html><meta charset="utf-8"><h1>Browser form</h1>
        <label for="field">Account</label><input id="field" value="PRIVATE">
        <button class="action" id="action">First</button><button class="action">Second</button>
        <select id="choice"><option value="a">A<option value="b" label="Second choice">B<option hidden value="PRIVATE">PRIVATE<option style="display:none" value="PRIVATE">PRIVATE<optgroup disabled><option value="c">C</select>
        <form id="form"><input id="required" required><input name="requestSubmit"></form>
        <input id="radio" type="radio" checked><input id="check" type="checkbox"><input id="file" type="file"><form id="login"><input id="masked" type="password" autocomplete="current-password" aria-label="PRIVATE" value="PRIVATE"></form>
        <input id="readonly" readonly><input id="otp" autocomplete="one-time-code"><textarea>PRIVATE</textarea>
        <div id="editor" contenteditable>PRIVATE</div><input id="hidden" type="hidden" value="PRIVATE">
        <div style="opacity:0">PRIVATE</div><button id="disabled" disabled>Disabled</button>
        <div style="position:relative;width:100px"><button id="covered">PRIVATE</button><span style="position:absolute;inset:0;background:black"></span></div>
        <div style="width:20px;white-space:pre;overflow:hidden">ok              PRIVATE</div>
        <button style="position:absolute;top:2000px" id="offscreen">PRIVATE</button>
        <div style="height:12px;overflow:hidden"><div style="margin-top:48px">PRIVATE</div></div>
        <output id="outcome"></output><script>try { (${exercise})(${operation}, ${upload}); document.querySelector('#outcome').textContent='passed'; }
        catch(e) { document.querySelector('#outcome').textContent=e.message; }</script>`);
    const chrome = process.env.CHROME_PATH || (process.platform === 'darwin' ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'chromium');
    const document = execFileSync(chrome, ['--headless', '--disable-gpu', '--disable-extensions', '--disable-background-networking', '--no-first-run', '--no-default-browser-check', `--user-data-dir=${path.join(directory, 'profile')}`, '--window-size=1200,800', '--dump-dom', pathToFileURL(html).href], {timeout: 30000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']});
    assert.equal(document.match(/<output id="outcome">([^<]*)<\/output>/)?.[1], 'passed');
    console.log('Browser DOM interaction checks passed');
} finally {
    fs.rmSync(directory, {recursive: true, force: true, maxRetries: 3});
}
