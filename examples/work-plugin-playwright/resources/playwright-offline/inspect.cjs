'use strict';

const fs = require('node:fs');
const path = require('node:path');

function readPages(files) {
  const root = fs.realpathSync(process.cwd());
  const demo = files.length === 0;
  if (demo) files = ['overview.html', 'details.html'];
  if (files.length > 8) throw new Error('最多检查 8 个页面');
  return files.map(file => {
    if (path.isAbsolute(file) || !/\.html?$/i.test(file)) {
      throw new Error('请传入项目内 HTML 文件的相对路径');
    }
    const source = fs.realpathSync(path.join(demo ? path.join(__dirname, 'examples') : root, file));
    const relative = path.relative(root, source);
    if (!demo && (path.isAbsolute(relative) || relative.startsWith(`..${path.sep}`))) {
      throw new Error('页面文件必须位于项目内');
    }
    if (!/\.html?$/i.test(source) || !fs.statSync(source).isFile()) {
      throw new Error('只支持普通 HTML 文件');
    }
    return { file, html: fs.readFileSync(source, 'utf8') };
  });
}

async function capture(page, input, directory, number) {
  await page.setContent(input.html);
  const result = {
    file: input.file,
    title: await page.title(),
    text: await page.locator('body').innerText(),
    screenshot: `page-${number}.png`,
    frames: [],
  };
  await page.screenshot({ path: path.join(directory, result.screenshot), fullPage: true });
  for (const frame of await page.locator('iframe[srcdoc]').all()) {
    if (!await frame.isVisible()) continue;
    const screenshot = `page-${number}-frame-${result.frames.length + 1}.png`;
    result.frames.push({
      title: await frame.getAttribute('title'),
      text: await frame.contentFrame().locator('body').innerText(),
      screenshot,
    });
    await frame.screenshot({ path: path.join(directory, screenshot) });
  }
  return result;
}

async function main() {
  const inputs = readPages(process.argv.slice(2));
  const runtime = path.resolve('.work-playwright');
  const modulePath = path.join(runtime, 'node_modules', 'playwright');
  if (!fs.existsSync(path.join(modulePath, 'package.json')) ||
      require(path.join(modulePath, 'package.json')).version !== '1.59.1') {
    throw new Error('请在项目 .work-playwright 目录准备 Playwright 1.59.1，详见 SKILL.md');
  }
  // Playwright can redirect launch() to a Selenium grid via this variable.
  delete process.env.SELENIUM_REMOTE_URL;
  process.env.PLAYWRIGHT_BROWSERS_PATH ??= path.join(runtime, 'browsers');
  const { chromium } = require(modulePath);
  const browser = await chromium.launch({ headless: true });
  try {
    const context = await browser.newContext({
      offline: true, javaScriptEnabled: false, serviceWorkers: 'block', acceptDownloads: false,
    });
    context.setDefaultTimeout(10000);
    await context.route('**/*', route => route.abort());
    const directory = fs.mkdtempSync('playwright-report-');
    const pages = [];
    for (const input of inputs) {
      pages.push(await capture(await context.newPage(), input, directory, pages.length + 1));
    }
    const report = path.join(directory, 'report.json');
    fs.writeFileSync(report, JSON.stringify({ pages }, null, 2) + '\n');
    console.log(report);
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error.message);
  process.exitCode = 1;
});
