part of 'work_node.dart';

const _appDocsEn = r'''# WorkrPi App Guide

WorkrPi App runs on Android and iOS. The computer's node owns projects, conversations and accepted work. That work can continue while the phone is offline.

## Connect and reconnect

- On the computer, go to Settings → Collaboration and allow WorkrPi connections. Use Nearby nodes on the same network, scan the node's QR code, or sign in with its shared password.
- For roaming, enable pairing and automatic reconnection in the computer's External discovery settings. Scan and choose Confirm pairing and sign in. Connection diagnostics shows the active path and connection status.
- The banner below a conversation title shows reconnect and catch-up progress. Use Reconnect to retry. Verify a changed certificate against the computer's Address and certificate settings. Sign in or pair again when the app indicates that authorization has expired.

## Projects and conversations

- Open the session sidebar at the top left. Search or use the filter button. Choose All projects or Clear filters to restore the list.
- Use the folder-plus button beside the node to add an existing folder or create a project. For a new project, select its parent folder and confirm the full destination. Use the plus button on a project row to start a session there.
- Tap a conversation row to open it and clear its unread marker. The grid button in the conversation opens its available actions.

## Attachments and file previews

- Use the paperclip to choose PNG or JPEG images or UTF-8 text attachments. Tap an attachment to preview it or use its remove button. HTML files support a static page preview and source view.
- Open a file from the project browser or a project file link in a reply. Markdown defaults to its rendered view. Use View source to see the original text. Links with source lines open directly at that line.
- In a file preview, swipe left for the next file in its folder and right for the previous one, or use the header arrows. A zoomed image pans under a swipe.
- Use Back to return to the conversation. Use Go up one level to navigate inside the project browser.

## Follow-ups, notifications and updates

- During a run, use Add to message queue when supported. Follow-ups with attachments can be saved on this device until the node is idle. After an uncertain submission, let the conversation sync and check its history and queue before resending.
- Configure completion, failure and approval alerts in Settings. System notifications require system permission. The operating system controls background execution.
- Settings → About → Changelog shows the installed version's notes. On supported Android ARM64 installs, App updates checks official builds and shows the new release notes before installation.
''';

const _appDocsZh = r'''# WorkrPi App 使用指南

适用于 Android 和 iOS。电脑上的节点保存项目和会话。手机离开对话或暂时断网时，节点可以继续执行已确认的任务。

## 连接和重连

- 在电脑「设置 → 工作协同」启用本机协同，打开「允许 WorkrPi 连接」。同网时可用「附近节点」，也可扫电脑协同首页的二维码或用共享密码登录。
- 跨网使用需要在电脑「外网发现」中允许跨网配对和自动重连。手机扫码后点「确认绑定并登录」。在「连接诊断」查看当前连接路径和状态。
- 会话标题下的提示会显示重连、权限确认和消息同步进度。可以点「重连」。如提示证书有变，先在电脑的「地址与证书」核对指纹。如登录失效，按提示重新登录或扫码。

## 项目和会话

- 从左上角打开会话侧栏。使用搜索框或漏斗按钮筛选，选「全部项目」或「清除筛选」恢复列表。
- 点节点旁的文件夹加号，可「添加已有目录」或「新建项目」。新建时选保存位置，确认完整路径。点项目行的加号，在该项目中新建会话。
- 点会话行打开。列表的未读信封会在点开后消失。点会话右上角的四宫格可查看该会话提供的操作。

## 附件与文件预览

- 点输入框旁的回形针，选择 PNG、JPEG 或 UTF-8 文本附件。点缩略图或文件名预览，点叉号移除。HTML 附件可点开查看静态网页排版或源码。
- 在项目浏览器里点文件，或点回复中的项目文件链接。Markdown 默认显示正文，可用「查看源码」。带行号的链接打开源码对应行。
- 同一目录内左滑看下一项，右滑看上一项，或点标题下方的箭头。放大图片后滑动用于拖动画面。
- 「返回」回到会话，「返回上一级」在项目浏览器内导航。

## 后续消息、通知和更新

- 运行中可按会话能力选择「加入消息队列」，带附件可选「保存在本机，空闲后发送」。如果发送结果待核对，先等重连和同步，再检查记录和队列。
- 「设置」可配置完成、失败和审批提醒。系统通知还需要系统授权。应用在后台时由系统决定何时可运行。
- 「设置 → 关于 → 更新日志」查看当前版本说明。Android ARM64 可在「应用更新」检查新版、阅读新版说明和下载安装。
''';
