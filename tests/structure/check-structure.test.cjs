// Exercise repository guards without rewriting the checkout.
const { test } = require('node:test');
const fs = require('node:fs');
const { checkProductDocs } = require('../../tools/review/check-product-docs.cjs');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const path = require('node:path');
const root = path.resolve(__dirname, '../..');
const baseline = require('../fixtures/baselines/prototype-review-baseline.json');

function check(mode) {
  const script = `
    const fs = require('node:fs');
    const original = fs.readFileSync;
    const mode = ${JSON.stringify(mode)};
    fs.readFileSync = function(file, ...args) {
      let result = original.call(this, file, ...args);
      const name = String(file).replace(/\\\\/g, '/');
      if (name.includes('/design/clarity-workbench/') && Buffer.isBuffer(result)) {
        const lf = result.toString('latin1').replace(/\\r\\n/g, '\\n');
        if (mode === 'lf') result = Buffer.from(lf, 'latin1');
        if (mode === 'crlf') result = Buffer.from(lf.replace(/\\n/g, '\\r\\n'), 'latin1');
        if (mode === 'drift') result = Buffer.concat([result, Buffer.from('changed')]);
      }
      if (mode === 'missing-language' && name.endsWith('/docs/README.md') && typeof result === 'string') {
        result = result.replace('README.zh-CN.md', 'README.md');
      }
      if (mode === 'missing-script' && name.endsWith('/.github/workflows/build.yml') && typeof result === 'string') {
        result = result.replace('./apps/work-desktop/bundle-macos.sh', './apps/work-desktop/missing-bundle.sh');
      }
      return result;
    };
    require(require('node:path').join(process.cwd(), 'tools/review/check-structure.cjs'));
  `;
  return spawnSync(process.execPath, ['-e', script], { cwd: root, encoding: 'utf8' });
}

for (const mode of ['lf', 'crlf']) {
  test(`frozen design accepts ${mode.toUpperCase()} checkouts`, () => {
    const result = check(mode);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /PASS product docs/);
    assert.ok(result.stdout.includes(`${Object.keys(baseline.hashes).length} unchanged design files`), result.stdout);
  });
}
for (const [mode, error] of [
  ['drift', /Frozen design changed/],
  ['missing-script', /Missing workflow script/],
  ['missing-language', /missing language switch/],
]) {
  test(`structure guard rejects ${mode}`, () => {
    const result = check(mode);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, error);
  });
}

// Check failure cases against in-memory edits, leaving the checkout untouched.
const bundledGuide = 'apps/work-desktop/agent-extension/src/desktop-docs.zh-CN.md';
const phoneGuide = 'apps/work-mobile/README.zh-CN.md';
const read = file => fs.readFileSync(path.join(root, file), 'utf8');

test('product docs accept CRLF and ignore commented or historical examples', () => {
  const result = checkProductDocs(file => {
    const text = read(file).replace(/\r?\n/g, '\r\n');
    if (file === bundledGuide) return text + '\r\n<!-- 「应用更改」 -->';
    if (file.endsWith('/curated-packages.zh-CN.md')) return text + '\r\n「资源目录 → 插件」';
    return text;
  });
  assert.match(result, /PASS product docs/);
});

for (const [scenario, file, from, to, error] of [
  ['renamed action despite a comment', 'apps/work-desktop/src/provider_definition.rs',
    'self.tr("加入草稿", "Add to Draft")', 'self.tr("暂存", "Stage") /* self.tr("加入草稿", "Add to Draft") */',
    /provider_definition\.rs: control 「加入草稿」/],
  ['wrong menu order', bundledGuide, '设置 → 工作协同 → 通过浏览器访问', '设置 → 通过浏览器访问 → 工作协同',
    /desktop-docs\.zh-CN\.md: missing menu path .*通过浏览器访问/],
  ['outdated queue name', bundledGuide, '「已发送 · 等待处理」', '「引导本轮」', /obsolete control 「引导本轮」/],
  ['missing immediate send tooltip', 'apps/work-desktop/src/message_queue.rs',
    '立即发送给当前任务', '排队发送', /immediate send action/],
  ['missing attachment path warning', 'apps/work-desktop/src/message_queue.rs',
    'rpi-attachments', 'another-directory', /attachment path warning/],
  ['missing attachment directory', bundledGuide, 'rpi-attachments/', 'another-directory/', /local attachment directory/],
  ['missing unified QR entry', phoneGuide, '「显示本机二维码」', '打开二维码', /missing 「显示本机二维码」/],
  ['missing mobile pairing action', phoneGuide, '「确认绑定并登录」', '确认', /work-mobile\/README\.zh-CN\.md: missing 「确认绑定并登录」/],
  ['stale model page size', 'apps/work-desktop/src/provider_cards.rs', 'MODEL_PAGE: usize = 5;', 'MODEL_PAGE: usize = 6;',
    /expected MODEL_PAGE = 6/],
  ['stale mobile queue limit', phoneGuide, '每个会话最多 8 条', '每个会话最多 9 条', /expected maxLocalFollowUps = 8/],
  ['obsolete installation tip', 'apps/work-desktop/src/resource_portal.rs',
    '「已安装 → 技能」', '「技能 → 已安装」', /resource_portal\.rs: obsolete control/],
  ['Web security removed from the Web page', 'apps/work-desktop/src/settings.rs',
    'self.browser_security(cx)', 'self.security_group(cx)', /Web 信任域名 belongs to the Web page/],
  ['wrong English menu order', 'apps/work-desktop/agent-extension/src/desktop-docs.md',
    'Settings → Collaboration → Browser Access', 'Settings → Browser Access → Collaboration', /missing menu path/],
  ['missing English pairing action', 'apps/work-mobile/README.md', 'Bind and sign in', 'Confirm', /missing English control/],
  ['stale English queue limit', 'apps/work-mobile/README.md', '8 local follow-ups', '9 local follow-ups', /expected maxLocalFollowUps = 8/],
  ['detached Chinese guide', 'apps/work-desktop/agent-extension/src/lib.rs', 'desktop-docs.zh-CN.md', 'old.md', /missing bundled/],
  ['detached built-in guide', 'apps/work-desktop/agent-extension/src/lib.rs', 'desktop-docs.md', 'old.md', /missing bundled/],
]) {
  test(`product docs reject ${scenario}`, () => {
    const original = read(file);
    assert.ok(original.includes(from), `Update drift fixture for ${file}`);
    assert.throws(() => checkProductDocs(name => name === file ? original.replaceAll(from, to) : read(name)), error);
  });
}
