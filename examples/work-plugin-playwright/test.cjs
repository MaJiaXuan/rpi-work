'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const script = path.resolve('resources/playwright-offline/inspect.cjs');

function run(args, cwd = process.cwd()) {
  return spawnSync(process.execPath, [script, ...args], { cwd, encoding: 'utf8', timeout: 60000 });
}

function inspect(t, ...args) {
  const result = run(args);
  assert.equal(result.status, 0, result.error?.message || result.stderr);
  const report = result.stdout.trim();
  const dir = path.dirname(report);
  assert.match(dir, /^playwright-report-[a-zA-Z0-9]{6}$/);
  t.after(() => fs.rmSync(dir, { recursive: true }));
  const { pages } = JSON.parse(fs.readFileSync(report, 'utf8'));
  for (const page of pages) {
    for (const item of [page, ...page.frames]) {
      const png = fs.readFileSync(path.join(dir, item.screenshot));
      assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
      assert.ok(png.readUInt32BE(16) > 0 && png.readUInt32BE(20) > 0);
    }
  }
  return pages;
}

test('示例打开两个页面，分别读取并截图主文档和内联框架', t => {
  const pages = inspect(t);
  assert.deepEqual(pages.map(p => p.title), ['巡检总览', '巡检记录']);
  assert.match(pages[0].text, /温室巡检总览/);
  assert.equal(pages[0].frames.length, 1);
  assert.equal(pages[0].frames[0].title, '北区传感器');
  assert.match(pages[0].frames[0].text, /湿度 68%/);
  assert.match(pages[1].text, /南区\s+53%\s+待复查/);
  assert.deepEqual(pages[1].frames, []);
});

test('项目内自选页面支持空格路径，禁用页面脚本和隐藏的 iframe', t => {
  const dir = fs.mkdtempSync('test pages-');
  t.after(() => fs.rmSync(dir, { recursive: true }));
  const file = path.join(dir, 'page.html');
  fs.writeFileSync(file, `<title>静态</title><p>内容</p><iframe hidden srcdoc="隐藏"></iframe>
    <script>document.title = '脚本已执行'</script>`);
  const pages = inspect(t, file);
  assert.equal(pages.length, 1);
  assert.equal(pages[0].title, '静态');
  assert.equal(pages[0].text, '内容');
  assert.deepEqual(pages[0].frames, []);
});

test('拒绝非 HTML 输入和越界文件，缺依赖时给出提示', t => {
  const dir = fs.mkdtempSync('empty-project-');
  t.after(() => fs.rmSync(dir, { recursive: true }));
  for (const [args, message] of [
    [['plugin.json'], /相对路径/],
    [['../resources/playwright-offline/examples/overview.html'], /必须位于项目内/],
    [[], /准备 Playwright 1.59.1/],
  ]) {
    const result = run(args, dir);
    assert.equal(result.status, 1);
    assert.match(result.stderr, message);
  }
});
