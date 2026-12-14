// Stay offline. Check production control labels, menu paths and limits against user-facing docs.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const root = path.resolve(__dirname, '../..');
const desktop = 'apps/work-desktop/README.md';
const mobile = 'apps/work-mobile/README.md';
const help = 'apps/work-desktop/agent-extension/src/desktop-docs.md';
const guide = 'docs/guides/desktop-user-guide.md';
const models = 'docs/guides/provider-management.md';
const sessions = 'docs/guides/codex-interactions.md';
const connections = 'docs/guides/node-connection.md';
const http = 'docs/guides/desktop-http.md';
const resources = 'docs/guides/portal-resources.md';
const packages = 'docs/guides/curated-packages.md';
const plugins = 'docs/guides/work-plugin-spec.md';
const chinese = file => file.replace(/\.md$/, '.zh-CN.md');
const rust = name => `apps/work-desktop/src/${name}.rs`;
const dart = name => `apps/work-mobile/lib/src/${name}.dart`;

function checkProductDocs(read = file => fs.readFileSync(path.join(root, file), 'utf8')) {
  const cache = new Map();
  function source(file) {
    if (!cache.has(file)) {
      const code = read(file).split(/#\[cfg\(test\)\]\s*mod tests\b/)[0];
      cache.set(file, code.replace(/^\s*\/\/.*$/gm, '').replace(/\/\*[\s\S]*?\*\//g, ''));
    }
    return cache.get(file);
  }
  const docs = new Map();
  const retired = ['引导本轮', '应用更改', '添加独立凭据', '释放空闲原生宿主', '授权连接',
    '节点发现', '附近发现', '可以被发现', '工作协同 → rpi-web', '技能 → 已安装',
    '资源目录 → 插件', '插件 → 官网目录'];
  function checkRetired(file, paths) {
    for (const old of retired) {
      assert(!paths.some(menu => ` → ${menu} → `.includes(` → ${old} → `)),
        `${file}: obsolete control 「${old}」`);
    }
  }
  const visibleText = text => text.replace(/\r\n/g, '\n')
    .replace(/<!--[\s\S]*?-->/g, '').replace(/^```.*?^```/gms, '');
  const pathsIn = body => [...body.matchAll(/「([^「」\n]+)」/g)]
    .map(match => match[1].replace(/\s*→\s*/g, ' → '));
  for (const file of [desktop, mobile, help, guide, models, sessions, connections, http,
    resources, packages, plugins, 'docs/guides/collaboration-network.md']) {
    const english = visibleText(read(file));
    const current = read(chinese(file));
    const body = visibleText(file === packages ? current.split('## 旧版精选目录说明')[0] : current);
    const paths = pathsIn(body);
    docs.set(file, { english, body, paths, labels: new Set(paths.flatMap(menu => menu.split(' → '))) });
    checkRetired(file, paths);
  }
  // The same paths occur in inline tips shown while editing a provider or installing resources.
  for (const name of ['provider_definition', 'provider_model_list', 'provider_settings', 'resource_portal']) {
    checkRetired(rust(name), pathsIn(source(rust(name))));
  }
  let checked = 0;
  function controls(file, targets, ...labels) {
    // Read both labels from the same translator, button or settings entry.
    const translations = source(file).matchAll(
      /(?:\.(?:tr|text)\(|\b_button\(|\blabels:\s*\()\s*["']([^"'\n]+)["']\s*,\s*["']([^"'\n]+)["']/g);
    const live = new Map();
    for (const [, zh, en] of translations) {
      if (!live.has(zh)) live.set(zh, new Set());
      live.get(zh).add(en);
    }
    for (const label of labels) {
      assert(live.has(label), `${file}: control 「${label}」 changed, review ${targets.join(', ')}`);
      for (const target of targets) {
        assert(docs.get(target).labels.has(label), `${chinese(target)}: missing 「${label}」 from ${file}`);
        const english = docs.get(target).english.toLowerCase();
        assert([...live.get(label)].some(name => english.includes(name.toLowerCase())),
          `${target}: missing English control "${[...live.get(label)].join(' / ')}" from ${file}`);
      }
      checked++;
    }
  }
  function route(targets, menu, english) {
    for (const target of targets) {
      assert(docs.get(target).english.includes(english), `${target}: missing menu path "${english}"`);
      assert(docs.get(target).paths.includes(menu), `${chinese(target)}: missing menu path 「${menu}」`);
    }
  }

  const desktopGuides = [guide, help];
  const providers = [...desktopGuides, models, desktop];
  const access = [...desktopGuides, connections, desktop];
  controls(rust('settings'), desktopGuides, '模型', '工作协同', '资源目录', '资源配置');
  controls(rust('help'), [...desktopGuides, desktop], '使用帮助');
  controls(rust('sidebar/mod'), desktopGuides, '新对话', '核对新会话');
  controls(rust('transcript_search'), desktopGuides, '搜索全部历史', '包含工具输出');
  controls(rust('composer_picker'), desktopGuides, '取消待应用设置');
  controls(rust('message_queue'), [...desktopGuides, desktop, sessions], '节点已排队', '本机 · 待核对');
  controls(rust('message_queue'), [...desktopGuides, desktop], '本机待发送');
  controls(rust('transcript/render'), [...desktopGuides, desktop, sessions], '已发送 · 等待处理');
  controls(rust('session_action'), [...desktopGuides, desktop], '停止运行（Esc）');
  const queue = source(rust('message_queue'));
  assert(/Self::SendNow\s*\{\s*via_files:\s*false\s*\}\s*=>\s*\(\s*"arrow-up",\s*"立即发送给当前任务/.test(queue),
    'message_queue.rs: verify the immediate send action and its tooltip');
  assert(/Self::SendNow\s*\{\s*via_files:\s*true\s*\}\s*=>\s*\(\s*"arrow-up",\s*"立即发送[^"]*rpi-attachments[^"]*",\s*"Send now[^"]*rpi-attachments/.test(queue),
    'message_queue.rs: verify the attachment path warning on immediate send');
  for (const target of [...desktopGuides, desktop]) {
    const { body, english } = docs.get(target);
    assert(body.includes('rpi-attachments/') && english.includes('rpi-attachments/'),
      target + ': document the local attachment directory in both languages');
  }
  controls(rust('composer_error'), [...desktopGuides, sessions], '核对发送结果');
  controls(dart('conversation/conversation'), [mobile, sessions], '加入消息队列', '保存在本机，空闲后发送', '返回核对', '仍然发送');
  controls(dart('conversation/message_queue'), [mobile, sessions], '立即发送', '下一轮优先', '本机已暂停，请核对');
  controls(dart('conversation/message_queue'), [mobile], '放回草稿', '本机待发送');

  route(providers, '设置 → 模型 → 添加供应商', 'Settings → Models → Add Provider');
  controls(rust('provider_settings'), providers, '添加供应商');
  controls(rust('provider_quick_setup'), desktopGuides, '普通模式', '高级模式', '添加自定义供应商', '登录订阅', '完成登录');
  controls(rust('provider_quick_setup'), [models, help], '安装 rpi-provider', '打开授权页面');
  controls(rust('provider_switch'), [...desktopGuides, models], '全局默认模型', '更改', '重载空闲宿主');
  controls(rust('provider_cards'), providers, '最近使用', '收藏');
  controls(rust('provider_definition'), providers, '获取模型列表', '加入草稿', '仅保存', '保存更改', '保存并切换到当前会话');
  controls(rust('provider_definition'), [models, help, desktop], '检测连接并测试模型', '完成模型编辑');
  controls(rust('provider_model_list'), providers, '完成批量修改');
  controls(rust('provider_settings'), [models], '保存 API Key', '删除授权文件中的凭据', '删除服务商配置中的凭据');

  route(access, '设置 → 工作协同 → 连接另一台电脑', 'Settings → Collaboration → Connect to Another Computer');
  route([...access, mobile], '设置 → 工作协同 → 外网发现', 'Settings → Collaboration → Remote Discovery');
  route([...access, http], '设置 → 工作协同 → 通过浏览器访问', 'Settings → Collaboration → Browser Access');
  controls(rust('collaboration_pages'), [...access, mobile], '显示本机二维码');
  controls(rust('collaboration_pages'), [...desktopGuides, connections, mobile], '查看条件', '管理绑定', '登录与安全', '共享密码');
  controls(rust('collaboration_pages'), access, '连接另一台电脑', '局域网发现', '通过浏览器访问', 'Web 信任域名');
  controls(rust('collaboration_pages'), [...access, mobile], '外网发现', '绑定设备', '设置密码', '更改密码', '两步验证（2FA）');
  controls(rust('collaboration'), [...access, mobile], '允许 WorkrPi 连接', '允许跨网配对和自动重连');
  controls(rust('node_share'), [connections], '重新生成二维码');
  controls(dart('connect'), [connections, mobile, help], '最近连接', '连接诊断');
  controls(dart('connect'), [connections, mobile, ...desktopGuides], '确认绑定并登录', '授权并打开');
  assert(/Page::Web\b[^}]*\bself\.browser_security\(/.test(source(rust('settings'))),
    'settings.rs: verify Web 信任域名 belongs to the Web page');
  const security = source(rust('collaboration_pages')).match(/fn browser_security\b[\s\S]*?\n    }/);
  assert(security?.[0].includes('"Web 信任域名"'), 'collaboration_pages.rs: check Web 信任域名 in browser_security');

  route([...desktopGuides, desktop, packages, resources], '设置 → 集成 → 资源配置', 'Settings → Integrations → Resource Configuration');
  route([help, packages, resources], '设置 → 集成 → 资源目录 → 发现资源', 'Settings → Integrations → Resource Catalog → Discover');
  route([plugins], '设置 → 集成 → 资源目录 → 已安装 → 插件', 'Settings → Integrations → Resource Catalog → Installed → Plugins');
  controls(rust('resource_settings'), [...desktopGuides, desktop], '发现资源', '已安装', '下载任务', '插件');
  controls(rust('resource_configuration'), [...desktopGuides, desktop, packages], '项目默认配置', '会话配置');
  controls(rust('session_capabilities'), desktopGuides, '查看已加载项', '管理能力', '恢复项目默认');
  controls(rust('plugins/page'), [...desktopGuides, desktop, plugins], '导入插件 TAR');
  controls(rust('resource_portal'), [help, packages, resources], '信任并安装');

  function limit(file, name, targets, [pattern, englishPattern]) {
    const match = source(file).match(new RegExp(`\\bconst\\s+${name}(?:\\s*:\\s*usize)?\\s*=\\s*(\\d+);`));
    assert(match, `${file}: cannot find ${name}`);
    for (const target of targets) {
      const values = [...docs.get(target).body.matchAll(pattern)].map(found => found[1]);
      assert(values.length && values.every(value => value === match[1]),
        `${chinese(target)}: expected ${name} = ${match[1]} from ${file}, found ${values.join(', ') || 'no limit'}`);
      const limits = [...docs.get(target).english.matchAll(englishPattern)].map(found => found[1]);
      assert(limits.length && limits.every(value => value === match[1]),
        `${target}: expected ${name} = ${match[1]} from ${file}`);
    }
    return match[1];
  }
  limit(rust('provider_cards'), 'MODEL_PAGE', providers,
    [/每页最多(?:显示)?\s*(\d+)\s*个模型/g, /up to (\d+) models per page/gi]);
  limit(rust('provider_definition'), 'MAX_MODELS', [desktop, models],
    [/最多配置\s*(\d+)\s*个自定义模型/g, /up to (\d+) custom models/gi]);
  const messages = [/每个会话最多(?:保存|暂存)?\s*(\d+)\s*条/g, /up to (\d+) local follow-ups per session/gi];
  const local = limit(rust('message_queue'), 'MAX_DEFERRED_PROMPTS', [...desktopGuides, desktop, sessions], messages);
  assert.equal(limit(dart('conversation/draft_store'), 'maxLocalFollowUps', [mobile, sessions], messages),
    local, 'Desktop and mobile local queue limits differ');
  const extension = 'apps/work-desktop/agent-extension/src/lib.rs';
  for (const file of [help, chinese(help)]) {
    const relative = path.posix.relative(path.posix.dirname(extension), file);
    assert(source(extension).includes(`include_str!("${relative}")`), `${extension}: missing bundled ${file}`);
  }
  controls(rust('help'), [...desktopGuides, desktop], '临时项目');
  assert(source(rust('help')).includes('SessionCreation::Help'), 'help.rs: verify saved local conversation creation');
  return `PASS product docs: ${checked} control checks, ${docs.size} bilingual guides, 4 limits, bundled desktop help`;
}

if (require.main === module) console.log(checkProductDocs());
module.exports = { checkProductDocs, appDocs: [desktop, mobile, help] };
