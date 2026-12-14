// Run with node tests/e2e/browser-upload.cjs. CHROME_PATH overrides the browser.
const assert = require('node:assert/strict');
const {execFileSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function exercise(upload) {
    const input = document.querySelector('#files');
    const request = {url: location.href, selector: '#files', token: 'original', count: 2};
    const files = [
        {name: '资料.PDF', type: 'application/pdf', data: btoa('ab')},
        {name: 'notes.txt', type: 'text/plain', data: btoa('XYZ')},
    ];
    const events = [];
    for (const type of ['input', 'change']) input.addEventListener(type, () => events.push(type));
    function equal(actual, expected, label) {
        if (actual !== expected) throw Error(`${label} expected ${expected}, got ${actual}`);
    }
    const attach = () => upload({...request, files});
    equal(upload({...request, origin: 'https://other.invalid'}), 'changed', 'origin');
    equal(upload({...request, selector: ' '}), 'selector', 'blank selector');
    equal(upload(request), 'multiple', 'single-file control');
    equal(upload({...request, count: null, picker: true}), 'ready', 'single picker');
    input.multiple = true;
    equal(upload({...request, count: null, picker: true}), 'ready_multiple', 'multi picker');
    input.setAttribute('webkitdirectory', '');
    equal(upload(request), 'unsupported', 'directory input');
    input.removeAttribute('webkitdirectory');
    input.accept = 'image/*,.pdf';
    equal(upload(request), 'ready', 'batch preflight');
    equal(attach(), 'format', 'unsupported second file');
    input.accept = '.pdf, text/*';
    equal(upload(request), 'ready', 'ready for change');
    input.accept = 'application/pdf, text/plain';
    equal(attach(), 'changed', 'changed accept');
    equal(upload(request), 'ready', 'ready for stale request');
    equal(upload({...request, token: 'replacement'}), 'ready', 'replace request');
    equal(attach(), 'changed', 'old token');
    equal(upload({...request, token: 'replacement', files: files.slice(1)}), 'changed', 'wrong count');
    equal(upload(request), 'ready', 'ready before history navigation');
    window.dispatchEvent(new Event('pagehide'));
    equal(attach(), 'changed', 'restored document');
    equal(upload(request), 'ready', 'ready before malformed input');
    equal(upload({...request, files: [files[0], {...files[1], data: '%%'}]}), 'failed', 'bad base64');
    equal(input.files.length, 0, 'atomic batch');
    equal(events.length, 0, 'no failure events');
    input.accept = '.pdf, text/*';
    equal(upload(request), 'ready', 'valid batch');
    equal(attach(), 'attached', 'attached batch');
    equal(attach(), 'changed', 'one-use token');
    equal(input.files.length, 2, 'number of files');
    equal(input.files[0].name, files[0].name, 'first name');
    equal(input.files[1].type, files[1].type, 'second type');
    equal(input.files[1].size, 3, 'second size');
    equal(events.join(','), 'input,change', 'event order');
    const single = {...request, count: 1};
    input.multiple = false;
    equal(upload(single), 'ready', 'single generic file');
    equal(upload({...single, files: [files[1]]}), 'attached', 'single generic file attached');
    equal(input.files.length, 1, 'previous selection replaced');
}

const upload = fs.readFileSync(path.join(__dirname, '../../apps/work-desktop/src/browser_upload.js'), 'utf8');
const page = `<input id="files" type="file"><output></output><script>
try { (${exercise})(${upload}); document.querySelector('output').textContent = 'passed'; }
catch (e) { document.querySelector('output').textContent = e.message; }</script>`;
const chrome = process.env.CHROME_PATH || (process.platform === 'darwin' ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' : 'chromium');
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browser-upload-'));
try {
    const result = execFileSync(chrome, ['--headless', '--disable-gpu', '--disable-background-networking', '--disable-extensions',
        '--no-first-run', '--no-default-browser-check', `--user-data-dir=${profile}`, '--dump-dom', `data:text/html;charset=utf-8,${encodeURIComponent(page)}`],
        {timeout: 30000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']});
    assert.equal(result.match(/<output>([^<]*)<\/output>/)?.[1], 'passed');
    console.log('Browser file upload checks passed');
} finally {
    fs.rmSync(profile, {recursive: true, force: true, maxRetries: 3});
}
