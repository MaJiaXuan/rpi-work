# Playwright 离线检查

可选的 WorkrPi v2 插件 `example.playwright` 提供输入区按钮和随包技能 `playwright-offline`。发送草稿后，已启用技能的本机 RPI 会话可通过 `bash` 调用 Node.js 脚本。每次运行启动独立的无头 Chromium，创建临时上下文，逐个打开标签页，读取页面和可见的 `iframe srcdoc`，截图并关闭浏览器。不会读取或同步工作台的标签、账号、Cookie 或浏览器配置。宿主无需安装 Playwright，也没有新增桌面工具或原生扩展。

## 在源码目录试跑

从仓库根目录进入示例。使用 Node.js 22 和 npm，以下命令适用于 Bash 或 Zsh。首次准备可能需要从 npm 和 Playwright 下载软件，仅安装到当前目录下的 `.work-playwright/`。脚本会加载此目录里的代码，请只在受信任的项目运行。

```sh
cd examples/work-plugin-playwright
npm install --prefix .work-playwright --ignore-scripts --save-exact --no-audit --no-fund playwright@1.59.1
PLAYWRIGHT_BROWSERS_PATH="$PWD/.work-playwright/browsers" node .work-playwright/node_modules/playwright/cli.js install chromium --only-shell
node resources/playwright-offline/inspect.cjs
node --test test.cjs
```

已有离线缓存时，给 `npm install` 加 `--offline`，跳过浏览器安装，在运行脚本和测试的环境中将 `PLAYWRIGHT_BROWSERS_PATH` 指向已有浏览器缓存根目录。Playwright 1.59.1 需要匹配的 Chromium Headless Shell 1217。桌面会话可能没有继承终端的环境变量，默认在当前项目的 `.work-playwright/browsers` 查找。缺少可执行文件时核对路径和版本，Linux 还需要可运行 Chromium 的系统库。

无参数运行加载随包的 [巡检总览](resources/playwright-offline/examples/overview.html) 和 [巡检记录](resources/playwright-offline/examples/details.html)。标准输出给出新建的 `playwright-report-随机后缀/report.json` 路径。`pages` 数组按输入顺序记录来源、标题、正文、整页截图及 `frames`。所有截图路径相对于报告目录。预期有 `page-1.png`、`page-1-frame-1.png` 和 `page-2.png`，第一页框架显示“湿度 68%”，第二页记录南区“待复查”。测试使用真实 Chromium，验证文字、PNG、禁用网页脚本、隐藏框架、路径限制和依赖缺失，并清理测试自己创建的成功报告。

也可在当前项目指定 1 至 8 个本地文件，例如仅检查第二页。

```sh
node resources/playwright-offline/inspect.cjs resources/playwright-offline/examples/details.html
```

输入为项目内 UTF-8 `.html` 或 `.htm` 相对路径。脚本读取文件后用 `setContent` 渲染，禁用页面 JavaScript、Service Worker 和网络请求。请用内联样式和直接嵌入主文档的 `iframe srcdoc`。没有静态服务器，不解析相邻文件或提取 `iframe src` 子页面。仅检查可信静态样例，离线模式无法防止超大页面耗尽本机资源。文字和截图可能含有私密信息，分享或提交前请检查。每次运行使用新目录，失败时可能留下部分截图，以命令成功并返回报告路径为准。

## 打包与接入 WorkrPi

在示例目录执行以下命令。Python 3 脚本按固定清单生成未压缩 POSIX ustar，只包含根目录 `plugin.json`、`SKILL.md`、`inspect.cjs` 和两个 HTML 文件。无需安装运行依赖即可打包。

```sh
python3 package.py example.playwright-1.0.0.tar
tar -tf example.playwright-1.0.0.tar
```

1. 在 WorkrPi 0.1.59 系列兼容版本中启动本机 rpi 节点，打开「设置 → 集成 → 资源目录 → 已安装 → 插件 → 导入插件 TAR」。核对归档和随包技能后按需确认安装。导入会向本机 rpi 全局资源目录登记技能，单独试跑无需导入。安装插件不会下载 Node.js、npm 依赖或浏览器。
2. 在要检查的项目根目录执行上面的两条依赖准备命令。若直接以此示例目录作为项目且已试跑，可复用现有环境。保持安装的技能目录不变。建议在项目忽略 `.work-playwright/` 和 `playwright-report-*/`。
3. 在该项目的本机 RPI 会话打开「当前会话能力 → 管理能力」，选择 `playwright-offline`，确认可用 `read`、`bash`，保存并核对已加载项。终端和会话都要能找到 `node`。
4. 点击输入区的「Playwright 离线检查」，核对草稿后发送。按钮只插入草稿。也可以直接发送“请用 playwright-offline 检查项目里的 demo/a.html 和 demo/b.html，列出页面和框架截图”。技能按已安装的 `SKILL.md` 所在位置找到脚本，以当前项目为工作目录。

卸载时先在会话中取消技能，再从「资源目录 → 已安装 → 插件」移除插件。全局技能可能仍供其他会话使用，确认不再引用后可在资源目录单独移除。项目内依赖和报告按需自行保留或清理。