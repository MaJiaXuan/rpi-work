# WorkrPi desktop workbench

**English** · [简体中文](README.zh-CN.md)

[Desktop user guide](../../docs/guides/desktop-user-guide.md) · [Desktop actions](agent-extension/src/desktop-docs.md#desktop-actions) · [Mobile client](../work-mobile/README.md) · [Layout reference](../../design/reui-message-layout/README.md)

From the repository root, choose one of the following commands. Set `RPI_WORK_PASSWORD` in the environment or `.env.local` for authenticated connections.

```bash
# Open the local workspace
task desktop

# Preview the sample layout
task desktop -- --sample

# Connect to an existing node
task desktop -- --connect http://127.0.0.1:13031

# Start without Task
cargo run --locked --manifest-path apps/work-desktop/Cargo.toml
```

Startup checks configured and common paths including `~/.local/bin` on macOS, then platform tools (`whereis`, `where.exe` or `command -v`). WorkrPi verifies version and RPC support before opening projects. If missing, let it download `rpi`, press Esc to cancel, retry or select an executable or installation folder. You can also connect directly to a remote node.

Extract the release first and keep the installation directory writable. Stable builds check on startup and every six hours. In Settings → About, manage automatic checks, download, restart and install, inspect the local host path or restart idle sessions. [Updates and signatures](../../docs/guides/automatic-updates.md)

New sessions use an updated host immediately. A manually selected rpi executable becomes active on the next local launch after version and RPC checks. Opening a release for the first time shows its offline changelog. Reopen it from About. On Linux install CJK fonts such as `fonts-noto-cjk` on Debian or Ubuntu if Chinese characters appear as boxes.

## Choose an agent

Open **Settings → Agents → Default agent** to choose the agent for new conversations. Existing sessions keep their agent. Click the agent name below the composer to return to settings. Expand the installed agent, sign in and test it. If login is required, finish setup and resend the preserved draft. For agents other than RPI, connect and select a model to create a session and see the options it reports.

Managed local Pi supports its own login or a supported local custom provider. Confirm the model source to share its API key with newly launched Pi processes. Switch back to independent Pi configuration to stop sharing.

## Models and reasoning

In **Settings → Models**, check the node first. Search by provider, model ID or display name. Click the count to expand a provider. Each provider shows up to 5 models per page. Filter by **Recent** or **Favorites**.

1. Open **Settings → Models → Add Provider**. In **Basic mode**, enter a preset provider's key or choose **Sign In to Subscription**. If prompted, select **Install rpi-provider**. Choose **Open Authorization Page**, authorize in the browser, paste the callback URL or code and click **Finish Sign-In**.
2. In **Advanced mode**, choose **Add custom provider**. Enter its ID, URL, protocol and credentials. Select **Fetch Models**, check the models and click **Add to Draft**, or enter them manually. Each provider supports up to 128 custom models.
3. Edit a model to check input types, reasoning and token limits. **Test connection and model** sends a short request that may incur charges. Select **Done Editing Model** or **Finish batch** to return to the form.
4. **Save Changes** and **Save Only** write the configuration. **Save and switch this session** also requests a switch after verification and updates the node default. For reasoning alone, apply the change to the session. If a saved model is missing, choose **Reload Idle Hosts** after the task finishes.

On the RPI welcome screen, selections stay with the new draft for this node and project. Browsing creates no session. Sending the first message creates one and verifies the model, then the reasoning level. If verification fails, keep the draft and use **Verify New Conversation** before retrying.

In a session, click a level or drag the slider to update the corresponding node default. The picker stays open while you adjust the level. Click outside or press Esc to dismiss it. Other sessions keep their selections. During a run, settings wait until idle. Use **Discard pending settings** to cancel. To change only the default for new conversations, click **Change** beside **Global Default Model**.

## Projects and conversations

The title shows the project and session, prefixed by the node for remote or multi-node work. Hover for the full path. Verify the target before editing, installing, committing, pushing or removing anything.

- Use **+** beside Projects to add a folder or node. Use the project row's **+** for a conversation. The header's **…** controls grouping and sorting. Running conversations stay in **Recent** even when their project is expanded. Other conversations shown in the project tree are omitted from **Recent**. **Pinned** and **Needs Attention** keep their own groups.
- Turn on **Settings → General → Open conversations in new tabs** to keep the current tab when switching conversations. This is off by default. An open conversation reuses its tab. You can also ⌘-click a sidebar conversation (Ctrl-click on Windows/Linux) or right-click it and press `T`.
- Right-click a conversation tab to create a tab, rename a conversation, or close the selected tab, other tabs, tabs to the right or all tabs. Closing a tab keeps the conversation. Use `⌘T` to create a tab and `⌘W` to close it (`Ctrl+T` and `Ctrl+W` on Windows/Linux). Use `Ctrl+Tab` and `Ctrl+Shift+Tab` to switch tabs.
- Expand the attention list for requests, approvals and unread failures. Opening a failure clears its alert. Outstanding requests remain until resolved.
- Press **⌘K** (Ctrl+K on Windows/Linux) to search projects and sessions across connected nodes. Type `>` for actions. Use **⌘F** or **Ctrl+F** for loaded messages, then **Search all history** for older messages or **Include tool output** for tool results. Enter and Shift+Enter move between matches.
- Use the session menu to rename, pin, archive or restore. Archives sync across devices. Recover hidden projects and archives at the bottom of the sidebar. Hiding affects only this device. Removing a project from the node hides it everywhere but keeps files and history. Add the same directory to regain access.
- Open **Context** below the composer for the current node and model. Open Settings via the gear or **⌘,** / **Ctrl+,**.
- On the local node, **New Conversation** and **Help** let you use the **Scratch Project** folder, pick another folder, or use the current project folder. Set the shared default in **Settings → General → Scratch Conversation Directory**. The folder and conversation history persist. Help opens a regular rpi session with the tools available to its project.

### Keyboard navigation and session details

Use ⌘ on macOS or Ctrl elsewhere with N for a new project conversation, B for the sidebar and Shift+B for the browser. Escape closes a narrow drawer. In global search, Enter opens the first result and ↓ focuses the list. Escape returns to your draft. Changing a transcript query stops loading earlier pages but retains merged messages.

Expand a project to see the first five conversations, then show more. Sort by creation or update time. The project menu also offers rename, pin, copy path and node information. Local folders can open in the system file manager. Use the archive list to restore with Tab then Enter or Space. Restoring from the sidebar opens the conversation directly.

Context shows the project, executing node, model, reasoning level, turns, pending messages, context usage and any missing execution permissions. Statistics below the composer show input including cache reads and writes, output, cache read share, context used, window, utilization and elapsed time. If session totals are unavailable, look for the last reported assistant usage. An approximation sign marks estimates, ≥ marks elapsed time observed since joining, and a dash indicates missing data.

## Drafts, follow-ups and approvals

Enter sends and Shift+Enter inserts a line break. Let the input method finish composing first. Use `@` to reference project files, **+** to attach, or drag files and paste screenshots in supported sessions. Copy images and files from messages using their copy buttons. Link-only attachments copy as URLs.

Desktop restores drafts by node, project and session, including attachment copies, references, inline feedback and web annotations. New conversations have separate project drafts. Remote nodes without stable identity keep drafts in the window only. Recheck changed references and diffs. Remove invalid attachments and add them again. To send an updated file, replace the saved copy.

| During a run | What happens |
| --- | --- |
| Enter | Eligible text appears as **Node · Queued**. Attachments, pending settings or earlier local items lead to **Local · Waiting**, up to 8 local follow-ups per session. Failed saves leave the draft intact. |
| Up arrow on a queued message | Sends text and text file contents to the current task. For local sessions, the desktop saves image and binary copies in the WorkrPi data directory under `attachments/`, grouped by project and conversation and sends absolute paths for the agent to read. Remote images wait for the next turn. Slash commands, pending approvals and settings can block immediate delivery. After acknowledgment the message appears as **Sent · Awaiting processing**. Running tools may finish first. |
| Play, pencil or × | Prioritize next turn, restore to draft or remove. |
| **Stop Run (Esc)** | Press the square or Esc. Returned messages go to the original session draft. |
| Switch sessions or restart | Local items wait for the original session even after switching. Disconnecting or exiting stops delivery. After restart, **Local · Review** items are paused. Check history, queue and model before acting on each one. |

Answer questions above the composer. Choose an option or enter a custom response when allowed, then submit. Review recorded answers in the transcript. Handle approvals separately. For unknown outcomes, use **Verify Delivery** to check the receipt or reload the session without resending. Expand or copy errors for details. Compact context if full or switch an unavailable model. The draft and attachments survive compaction.

With `rpi-btw` loaded, use `/btw question` for a separate answer while work continues. Open with `/btw` and stop with `/btw cancel`.

## Files, Git and review

- In **Files**, right-click a file to copy its path, inspect changes or add a reference. Right-click a directory or project heading to create files or folders, or paste a copied or cut file within the project. A cut moves the file on successful paste. Resolve unsaved edits before renaming or confirming deletion.
- Use the editor menu to find text or jump to a line or supported function. Use the tab menu to locate or close the file. Switch Markdown and HTML between source and preview. Click Markdown thumbnails to enlarge them. Preview supports relative project images and public HTTP(S) images. Image servers can see the requested URL and client IP.
- Save with **⌘S** or **Ctrl+S** when permitted. Disconnect checks that node for edits. Quitting or restarting for an update checks every window. Save all, discard or cancel. A failed save keeps the window and edits open. Hiding on macOS skips this prompt.
- Use **⌘P** / **Ctrl+P** to open by filename and **⌘⇧F** / **Ctrl+Shift+F** for project text. Right-click a folder to limit the search. Results open at the matching line.
- In **Changes**, compare staged and unstaged diffs. Local edits refresh automatically and remote projects refresh periodically. Right-click a diff line to open source or attach feedback to the next message. File and change lists offer commit history and comparison with the last commit.
- For local projects, enable Git shortcuts in Settings, then stage or unstage files individually. A dash indicates partial staging. Open the Git panel and use the sparkle button to send the staged diff to the current or default model for a commit message. Edit it, then commit staged changes or commit and push to the configured upstream. If the commit succeeded but push is unconfirmed, retry only the push with the up arrow.
- Run a review of the working tree in the current session or a separate conversation to preserve your draft.

## Multiple accounts in the embedded browser

Use HTTP(S) addresses. The embedded browser supports back, forward, reload, mobile viewport and opening externally. macOS uses WebKit and supports adding selected elements to a draft as annotations. Windows needs WebView2 Runtime. Linux X11 uses WebKitGTK 4.1. On Debian or Ubuntu install `libwebkit2gtk-4.1-0` to run and `libwebkit2gtk-4.1-dev` to build. Use the default browser on Wayland.

Select the target tab or pane and click **Upload Local Image** in the right panel toolbar. Choose a PNG, JPEG, GIF, WebP or BMP file up to 16 MiB. Check the site, container and file, then click **Upload Image**. Some sites upload immediately. For multiple file inputs, use the site’s own upload button. Embedded uploads work on macOS, Windows and Linux/X11. Use the default browser on Linux/Wayland.

**+** opens a regular tab with the former Personal login. The dropdown offers legacy Work tabs when detected. These appear in container management only while open in this window. Create a named container per account using the dropdown. Named containers persist after closing tabs. Tabs share site data within each container.

Check the URL and account before signing in. Enter sensitive passwords locally. An explicitly authorized assistant can fill a password without submitting the form. Tool arguments may remain in history.

Open container management from the dropdown or grid button. Select containers in order. Use side by side for two, 2×2 for three or four, 3×2 for five or six and 3×3 for seven to nine. Unopened containers start blank. Expand the whole panel or an individual pane. Click a pane title to select the tool target, indicated by a check mark. Open developer tools for the selected page. macOS favors the Web Inspector console. Use the Console tab on Windows or Linux/X11.

### Clear browser data

- Clear recently closed tabs to remove this window's restoration history. Opt out of future history to clear existing entries and keep logins. This persistent setting starts off and leaves open-tab navigation intact.
- Use a row's eraser for one container or clear all site data, including closed regular and legacy tabs. Review the count and confirm. This closes affected tabs, clears recent entries, cookies, caches and local storage, and keeps container names and IDs. Close affected tabs in other windows first. Sign in again afterward.
- Only named containers have a trash button. Permanent deletion also removes site data. Reusing a name creates a new ID.

## Resources and plugins

1. Open **Settings → Integrations → Resource Catalog → Discover**. Search by type or category and check project and node-wide installations. Choose Install, verify the node, scope, origin and version, then **Trust and Install**. Global resources are available to all projects on that node. Track progress under **Downloads**. Find official skill bundles under **Installed → Skills**.
2. Open **Settings → Integrations → Resource Configuration**. Choose **Project Defaults** for new sessions or expand the project and choose **Conversation Settings** for an existing session. Right-clicking a project or session provides shortcuts.
3. Confirm the target, select one main package, then skills and extensions. Search within a category or browse the catalog and return to finish editing. Save defaults or apply to the idle session. Undo unsaved changes if needed.
4. Open current session capabilities from the session menu or Context. **Show loaded items** lists skills, tools and extensions. Closed hosts may show saved selections only. The local MCP count indicates configuration, not connectivity. **Manage capabilities** changes this session after save and verification. **Restore project defaults** previews counts and resets resources, tool policy and guidance on confirmation. Model, reasoning, defaults and other sessions stay unchanged. Later default changes do not propagate.

For plugins, open **Discover → Plugins** or **Installed → Plugins → Import plugin TAR**. Refresh the list if needed. Review bundled resources, dependencies and panel permissions before confirming. Track installation in the preview or catalog. Open the panel from its plugin entry and revoke panel permissions in plugin details.

### Install by path, update or remove

The catalog shortcut opens Downloads when work or unseen results are pending. Otherwise it opens Discover and indicates available updates. Closing settings preserves downloads. With no project selected, Installed shows node-wide items. Official packages and skill bundles default to global scope. Extensions default to the selected project unless the view is global only.

Under Installed, choose More Actions to install from a node path. Select a target and enter the resource name and path. Use a package directory or a compiled native library. The source project determines path resolution and permissions for a global install. Check the installed node, scope and version after readback.

To uninstall, filter Installed by type. Inspect references in project defaults, existing and archived sessions, pending selections and local plugins. Restore archived sessions before editing. Clear references, save and return to recheck. Removing a skill bundle removes all its skills. The node checks again and may release idle hosts holding an extension before retrying. Verify the refreshed catalog. Managed entries also support update and reinstall.

Project defaults are stored under `project-resource-config/`. To clear them, choose node defaults and save the project setting. Returning from Downloads restores the original configuration target and refreshes changed revisions. Selecting a skill bundle as the main package replaces the previous main package. Open older sessions for initialization if prompted. Refresh after an uncertain save.

## Connect a computer or phone

On the host, open **Settings → Collaboration**, enable local collaboration, prepare `rpi-node` and restart as prompted. Turn on **Allow WorkrPi Connections**. Check the address and certificate fingerprint on the host.

- **Settings → Collaboration → Connect to Another Computer** offers nearby nodes, manual addresses, recent connections and QR images. Enable **LAN Discovery** on the host for local announcements. Disconnect to keep the recent entry. Removing the node from the sidebar also clears that entry, even offline. Saved passwords and remote data remain.
- Click **Show QR Code** in Collaboration. Scan with WorkrPi, verify the computer and tap **Bind and sign in** for pairing or **Authorize and open** for direct login. Each code works once for up to two minutes. Select **Generate New Code** after expiry.
- Under **Settings → Collaboration → Remote Discovery**, enable **Allow Remote Pairing and Reconnection** and restart when prompted. With a working pairing service, Android and iOS can pair over Wi-Fi or mobile data. The phone saves its device key in secure storage and renews access automatically. Open the computer from **Recent connections** and check the binding ID in **Connection diagnostics**. On the computer, choose **Requirements** before setup, **Bind Device** to display the code or **Manage Devices** to review and revoke access.
- Under **Sign-in and Security → Shared Password**, use **Set Password** or **Change Password**. Saving invalidates existing logins and unused codes immediately. For **Two-Factor Authentication**, scan with an authenticator and enter six digits. This applies to desktop and mobile password logins. QR and Web sign-in remain independent of 2FA.
- **Settings → Collaboration → Browser Access** controls Web access and **Web Trusted Domains** separately. Web uses the same password.

Desktop reuses a compatible official extension or calls `rpi install rpi-node` with the selected runtime. If hosting fails, view the error in Collaboration and continue local work. Hover over disabled controls for prerequisites. Browser Access can install and validate rpi-web independently. Set the port and start it, then open the ready address. A blank port uses the default on the next node start. `RPI_WORK_WEB_LISTEN_PORT` overrides saved values. See [HTTP configuration](../../docs/guides/desktop-http.md).

Pause connections to suspend client access. Turning local collaboration off also revokes all remote bindings and disables automatic startup. Local tasks and Web settings remain intact.

## Background operation

Open **Settings → General → Background Mode** in the local workbench on macOS, Windows or Linux. If Allow WorkrPi Connections is on, scan the single-use code in WorkrPi on your phone. With Web access enabled, you can choose **Open Web and Go to Background**. **Go to Background** keeps the local node and tasks running even when remote access is off.

- **Settings → General → Minimize to tray on close** is on by default on macOS and Windows. The minimize button always minimizes normally. Click **×** to keep tasks running in the background and request a system notification. With the switch off, closing the last window checks for unsaved files and quits WorkrPi.
- **macOS** — Choose **Show Workbench** from the menu bar to restore the window, or press `⌘Q` to quit. The menu bar also offers background mode.
- **Windows** — Click the WorkrPi tray icon to restore the window. Right-click it to enter background mode or choose **Quit WorkrPi**. If notifications are blocked, hover over the tray icon to check the background status.
- **Linux** — **Minimize on close** is off by default. Turn it on to minimize the window on close and request a background notification. Restore it from the taskbar or window switcher. Desktops with a compatible tray also offer **Enter Background Mode…** in the WorkrPi menu.

## Composer and transcript

Help sessions share the `scratch` folder under local configuration. Deleting a session keeps its files. Selected local sessions can use `desktop-docs` for help and `desktop-tools` for enabled actions. Custom resources may restrict tools.

Desktop stores drafts under `gpui-drafts`. Check delivery before allowing a retry. PNG, JPEG and UTF-8 text are supported. Remote images are oriented and scaled without changing originals. Limits are 4 images per message, 2000 px per side, 1 MiB each and 2 MiB total. Type `@directory/` and select with Enter or Tab. Accepted sends clear submitted references. Unknown results retain them.

Type `/` in an empty draft, navigate with arrows, select with Tab or Enter, dismiss with Esc. Use `/new`, `/status`, `/review`, `/skills`, `/skills name [instructions]` or `/skill:name [instructions]`. The host lists loaded skills or falls back to catalog candidates on older versions. Explicit calls send `SKILL.md` and your instructions to the model. Answer `rpi-ask-user` questions individually. Deferring preserves the response and ordinary draft.

Double-click the input to select a draft or double-click a message to select a word. Triple-click selects a paragraph or one line of code or tool output. Drag to extend or Shift-click from the selection start. After clicking a message, use ⌘/Ctrl+A to select its text, ⌘/Ctrl+C to copy and Esc to clear. Hover for link destinations and ⌘/Ctrl-click to open. Project-relative file links open in the Files pane; absolute paths, parent traversal, hidden directories and local schemes stay plain text.

In Appearance choose grouped tool summaries or expanded activity. Each mode remembers expansion per session. Group summaries count running and failed calls. Expand for arguments and results. Reading position follows the last stable message or scroll offset. Sessions left at the bottom reopen at the latest message. Copy replies, inspect tool activity, reopen a saved reading position or fork supported idle sessions. Timers show active work from first observation and prefer node durations at settlement. Idle gaps are excluded.

Markdown and standalone image links request thumbnails automatically. Click the image or its filename to open the preview on the right. PNG, JPEG, WebP, first GIF frame and BMP are supported. Public HTTP(S) requests expose IP and URL parameters without browser cookies or node credentials. Local nodes also support direct LAN IPv4 image links with file extensions on ports ≥1024. Oversized images (over 10 MiB), failures and unsupported URLs remain links.

## Preferences and storage

Use Settings → General to edit `settings.json`. Valid changes apply automatically. Choose appearance, avatars, density, typography, tool grouping, code wrapping and theme import/export. `messageWidth` accepts `narrow` (560 px), `standard` (720), `wide` (960) and `full`. Full-screen messages fill the area while the composer retains its width. Enable **Settings → Notifications → Session completion and approval notifications** to receive alerts. You can also find the switch by searching for “completion notification”.

Save settings with ⌘S or Ctrl+S. Invalid JSON and concurrent disk edits preserve the draft. In Appearance, import or export [theme JSON](../../examples/themes/codex-reading.json) with a unique ID. Version 2 applies conversation and code sizes and line height. User and assistant avatars are independently disabled by default. Enable either for the RPI logo or choose a PNG, JPEG, GIF or WebP. WorkrPi stores a 128×128 crop in settings. Adjust `avatars.user.visible` and `avatars.assistant.visible` or reset the associated `png` to null.

When enabled, in-app notifications open the affected session. Background notifications report status without titles, message text or approval details. Test delivery separately from the preference. Check OS permissions and focus settings. macOS bundles request permission while Cargo builds use `osascript`. Windows uses tray notifications. Linux requires a notification service and `notify-send`.

Fresh installs use `~/.rpi/workrpi/` under the user home (`%USERPROFILE%` on Windows).

| Directory | Contents |
| --- | --- |
| `config/` | Settings, connections, drafts, reading position and plugins |
| `data/node/` | Project and session registry, resource copies and sharing |
| `runtime/` | Managed host versions and selection |
| `cache/updates/` | Downloads and updater files |

Upgrades retain existing config, data and runtime directories under `~/Library/Application Support/rpi-work/`, `%LOCALAPPDATA%\rpi-work` or the XDG config and data roots (`~/.config`, `~/.local/share`). Set absolute `RPI_WORK_HOME` consistently before starting desktop, CLI and node. `RPI_WORK_CONFIG_DIR` and `RPI_WORK_DATA_DIR` take precedence. Existing data, attachments referenced by older messages, rpi data and browser caches stay in place.

Use standard JSON. Omitted fields use defaults. `color` accepts light, dark or system. Themes include codex, paper, ocean, graphite, reddit and IDs from `customThemes`. Switch away before removing a theme.

```json
{
  "color": "dark",
  "theme": "ocean",
  "largeText": true,
  "navigation": {
    "layout": "node"
  }
}
```

## Extensions and Host mode

- Turn on **General → Quick Access → Goal Mode** to check for `rpi-goal`. Git actions and the Collaboration shortcut are in the same group.
- Open **Tools & MCP → MCP Servers** to check for `rpi-mcp-adapter` and add a server on the computer running the node. The **Desktop Tools** tab manages built-in actions.
- Open **Chatbots** on the bot computer to check for `rpi-im-message`. Save a Feishu or WeCom profile and run the copied start command in a local terminal.

Click **Install Extension** to review the release. Check its source, choose the node and scope, then click **Trust and Install**. After the download, return to the feature to recheck installation. Alternatively, copy the install command, run it on the execution node and click **Recheck**. For Goal Mode and MCP, enable the extension in **Resource Configuration** and test in a new RPI chat.

Configure Streamable HTTP names and URLs in `~/.rpi/agent/mcp.json` (or `RPI_CODING_AGENT_DIR`) and copy the `mcp_list` instructions. Configure remote MCP on the executing computer.

Expand RPI in **Settings → Agents** to manage Host mode. On macOS and Linux, compatible `rpi --host` runtimes use the `WorkrPi` domain by default. Advanced settings show counts and configure domain, session cap (256) and idle timeout (0 disables). Local previews show saved messages until connected. Older or remote hosts wait for live history. Reopening within roughly 30 seconds may reuse a host with matching workspace, domain, runtime and extensions. Domain changes use `host.json` and preserve credentials and history. Restart idle sessions or apply to new sessions only.

## Messaging integrations

On the bot computer, configure Feishu App ID/Secret and long-connection `im.message.receive_v1` or a WeCom long-connection bot ID/Secret. Allow specific `chat_id` (Feishu), `chatid` (WeCom group) or `userid` (direct). Auto-reply starts off per bot.

Secrets typed into the masked form are saved in `~/.rpi/agent/im.json`. Existing configurations may use `appSecretEnv` or `botSecretEnv`. `RPI_IM_CONFIG` takes priority over project `.rpi/im.json` and then user settings. In **Settings → Chatbots**, install `rpi-im-message`, save a profile and run the copied command such as `rpi --im-message-server --im-profile feishu-main`. Stop with Ctrl+C. [Platform configuration](https://github.com/pi-rust/rpi-extension/tree/main/packages/rpi-im-message)

## Local templates and skills

Place [schema 1 JSON manifests](examples/workbench-starter.json) in `gpui-plugins` beside settings and open a new window. Try `/summarize` or `/test-plan`, then edit and send. Local templates work remotely. Use one plugin and 1–8 `promptTemplate` entries per manifest, ≤4096 bytes each. At most 32 manifests of 64 KiB each. IDs and commands start with lowercase letters and allow lowercase letters, digits and hyphens. IDs may include dots. Commands omit the slash, max 24 bytes. Built-ins are reserved. Filename order determines precedence. Invalid or conflicting manifests are logged and skipped.

Import `SKILL.md` or a skill directory with relative files under Skills. The executing node receives up to 128 files and 1 MiB per skill, including a UTF-8 `SKILL.md` of at most 64 KiB. Confirm the selected resources after readback. See [plugin archives and icons](../../docs/guides/work-plugin-spec.md#project-and-session-icons) and [provider management](../../docs/guides/provider-management.md).

## Build and platforms

Desktop has a separate Cargo workspace and lockfile. macOS uses `runtime_shaders` and supports Command Line Tools. Ubuntu 24.04 builds need Vulkan drivers at runtime. Windows release builds use Windows SDK `fxc.exe`. [CI packages](../../docs/guides/ci-builds.md)

```bash
cargo fmt --manifest-path apps/work-desktop/Cargo.toml -- --check
cargo test --manifest-path apps/work-desktop/Cargo.toml
cargo clippy --manifest-path apps/work-desktop/Cargo.toml --all-targets -- -D warnings
```

On macOS, restore from the menu bar or quit with ⌘Q to stop the owned node too. Packaging reads the minimum OS version and creates `dist/WorkrPi.app` with a Finder icon and ad hoc signature. Override the path with the second argument. Set `WORKRPI_MACOS_SIGN_IDENTITY` to a valid keychain certificate name or fingerprint for consistent keychain access. Invalid identities fail packaging.

```bash
cargo build --manifest-path apps/work-desktop/Cargo.toml --release --locked
bash apps/work-desktop/bundle-macos.sh apps/work-desktop/target/release/work-desktop
open 'dist/WorkrPi.app'
```
