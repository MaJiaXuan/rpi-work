# WorkrPi 桌面插件 SDK 与宿主接口

`work.mjs` 实现桌面交互面板协议 1，`work.d.mts` 提供 TypeScript 类型。运行 `node --test crates/foundation/work-plugin-api/sdk/work.test.mjs` 可验证通信层。

## 消息通道

将 `work.mjs` 作为 `panels/client.json` 声明的入口模块，或与自己的入口一起打包为单个 ES 模块。使用 HTML 内联脚本监听 `work-ready`，也可以在入口模块同步注册监听器。模块会校验握手来源，绑定专用消息端口，在页面关闭时释放未完成的请求。

```js
window.addEventListener('work-ready', async ({detail: work}) => {
  const off = work.onEvent(event => {
    if (event.type === 'hostState') console.log(event.field, event.value);
  });
  try {
    const first = await work.call('tools', {subscribe:true});
    console.log(first.value);
    // 使用结束时取消宿主订阅，off() 只移除当前 JS 监听器。
    await work.call('tools', {subscribe:false});
  } finally {
    off();
  }
}, {once:true});
```

`call` 使用 `component.json` 的动作 ID。上面的独立示例需要声明 `"tools":{"capability":"desktop.observeTools"}`。每个面板最多同时等待 8 个请求，默认 240 秒超时，第三个参数可指定毫秒数。超时只结束客户端等待。写操作、模型请求和启动任务均应先检查实际结果再决定是否重试。

在 TypeScript 中可以按面板实际声明的动作 ID 选择 `ProjectClient` 类型。这里的类型映射用于开发期检查，宿主在运行时仍会独立校验权限。

```ts
import type {ProjectClient} from './work.mjs'

window.addEventListener('work-ready', async ({detail}) => {
  const work: ProjectClient<{read:'desktop.files.read'}> = detail
  const page = await work.call('read', {path:'README.md'})
  console.log(page.sha256, page.nextOffset)
})
```

## 项目面板 API

下表每项都需要单独声明 `localOnly:true` 并在安装时授权。仅支持绑定当前本机项目的 `scope:"project"` 面板。宿主选择项目、工作目录和节点。请求不接受项目 ID、会话 ID、绝对路径或额外字段。归档变更、授权撤销或切换项目后旧面板无法继续获取结果。请求参数的 JSON 编码最多 16 KiB，响应最多 64 KiB，超限会报错。

| 能力 | 请求 | 结果与限制 |
| --- | --- | --- |
| `desktop.files.list` | `{path, cursor?}` | 根目录传空字符串。返回 `path, entries, pagination`，按 `pagination.nextCursor` 翻页。目录变化后从头读取 |
| `desktop.files.read` | `{path, offset?}` | UTF-8 文本页，读取磁盘上已保存的内容 |
| `desktop.files.search` | `{mode, directory, query}` | `mode` 为 `text` 或 `fileName`，查询最多 256 字节。返回 `{hits:[{path,line,preview}],truncated}` |
| `desktop.files.save` | `{path, expectedSha256, content}` | 原生确认后全量替换已有文本文件，最多 8192 字节。拒绝当前窗口打开的文档。内容与磁盘相同则按已保存处理，内容不同且版本过期时拒绝覆盖。返回 `{saved,sha256}` |
| `desktop.git.status` | `{offset?}` | 每页最多 50 个可见改动，返回 `{isRepository,branch,files,nextOffset}`，不含绝对根路径 |
| `desktop.git.diff` | `{path, staged, offset?}` | `staged` 是布尔值。只读对应范围存在的可见改动，按文本页返回 |
| `desktop.git.history` | `{path}` | 返回 `{entries,truncated}`，包含提交信息和相对路径 |
| `desktop.tasks.run` | `{suite}` | 原生确认后后台启动，返回 `{id,status:"running"}`。同一归档和项目只允许一个运行中任务 |
| `desktop.tasks.status` | `{}` | 读取该归档在本项目最近任务的 `{id,status,code,log}`。无记录时为 `{status:"idle"}` |
| `desktop.network.get` | `{url}` | 每次原生确认完整网址。仅接受规范 HTTPS 域名地址，最多 1024 字节，默认端口，公开 IPv4，禁用跳转和代理。无自定义请求头和 Cookie。返回 `{status,text}`，UTF-8 正文最多 32 KiB |
| `desktop.agent.run` | `{model:{provider,id}, prompt}` | 每次原生确认后创建一个独立无工具会话，核验实际模型和工具后发送。提示最多 4096 字节，不接受斜杠命令。返回 `{text,truncated}`，最多 8192 字节。请求会产生模型用量 |

路径使用 `/` 分隔。`.git`、`.rpi`、`.env*`、`.deploy`、`target`、`node_modules`、路径回退和盘符均不可用。文本分页返回 `{content,sha256,nextOffset}`，每页至多 8192 字节。使用返回的 UTF-8 字节偏移继续，`null` 表示末页。每页校验全文摘要，若发生变化请丢弃旧页并重读。保存总是替换全文，不能将第一页直接当成完整文件保存。

`tasks.run` 允许 `git`（暂存区 `diff --check`）、`cargo`（`test --locked --offline`）、`npm`（`--offline test`）、`python`（`-B -m unittest discover -v`）。项目代码拥有本机用户权限，可能修改文件或联网。超时为 180 秒，每个输出流仅保留最后 4 KiB。面板关闭后已启动的任务仍可运行，结果在本进程内从启动起可查询 15 分钟，新任务替换上一条。查询时核对 `id`，状态包括 `running`、`passed`、`failed`、`timeout`、`error` 和 `interrupted`。退出桌面后不恢复。

## 通知与工具事件

这两项单独授权，可供普通面板使用。

- `desktop.notify` 接收 `{text}`。显示带插件 ID 的工作台提示，限单行 256 字节，单个面板 4 秒内再次调用返回 `{shown:false}`。
- `desktop.observeTools` 接收 `{subscribe:true}` 或 `{subscribe:false}`，字段为 `tools`。当前会话最近最多 12 项工具的 `id`、`name`、`status` 通过 `hostState` 更新，不含参数和结果。无选中会话时值为 `null`。这是当前状态快照，短时间内的变化可能合并。
