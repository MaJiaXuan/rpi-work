# WorkrPi desktop help

**English** · [简体中文](desktop-docs.zh-CN.md)

## Desktop actions

Check Settings → Integrations → Tools & MCP → Desktop Tools for enabled actions. Use `desktop-tools` for the selected local session. Inspect context, run commands, open settings, manage projects and conversations, navigate files and reviews, control browser tabs, inspect providers, configure MCP, prepare resource installs, refresh collaboration or check for updates.

```json
{"action":"files.open","arguments":{"path":"src/main.rs","line":42}}
```

```json
{"action":"browser.screenshot"}
```

```json
{"action":"resources.install","arguments":{"kind":"extension","name":"rpi-mcp-adapter"}}
```

```json
{"action":"mcp.add","arguments":{"name":"docs","url":"https://example.com/mcp"}}
```

Use paths relative to the project and tab IDs from `browser.list`. Resource kinds are `extension`, `package`, `skill` and `plugin`. Pass `source` for local resources and a project file path for plugin TARs. For `awaiting_trust` or `awaiting_confirmation`, wait for the user to confirm in the workbench. Check `resources.list` afterward. Supply a model catalog `definition` to `providers.add` and enter keys in the desktop form. `mcp.add` and `mcp.update` accept an optional `headers` object whose values are strings. Omit it to preserve saved headers or supply `{}` to clear them. Enter credentials in **Settings → Integrations → Tools & MCP → MCP Servers**, since tool arguments can be recorded. MCP listings expose only names and transport types. Sessions use the loaded adapter's configuration.

### Project queries and panels

- `files.list` defaults to the project root. Use `path` for a subdirectory and pass `pagination.nextCursor` as `cursor` for the same path. `files.search` accepts `query`, an optional `directory` and `mode` (`text` by default or `fileName`).
- `files.resolve` checks a project-relative path or absolute Git worktree path with optional `line`. It returns `root`, `path`, `absolutePath`, `worktree` and a `linkPath` for replies. `files.open` accepts the same inputs. Text and images in other worktrees open read-only.
- `files.read` reads saved text. `git.diff` requires `staged` to select the index (`true`) or working tree (`false`). Both require a project-relative `path` and return `content`, full `sha256` and `nextOffset`. Continue with the byte `offset` until `nextOffset` is null. Restart if the digest changes.
- `git.status` lists the branch and changes with a file-based `offset`. Use `git.history` for a file’s commit history or `files.open_history` to display it in the inspector. Both take `path`. Set `compare` to `true` on `files.open_history` to compare against HEAD.
- `sessions.info` returns current session metadata. `sessions.resources` requests the resource configuration screen without changing selections.
- `plugins.panels` lists available tabs. Pass `plugin` and `panel` from a row to `plugins.open_panel`. `plugins.permissions` takes the plugin `id` and returns recorded grants for its installed version. `open_requested` acknowledges navigation only.

```json
{"action":"git.diff","arguments":{"path":"src/main.rs","staged":false}}
```

## Multiple accounts in the embedded browser

**+** opens a regular tab with the former Personal login. The dropdown offers legacy Work tabs when detected. These appear in container management only while open in this window. Create a named container per account using the dropdown. Named containers persist after closing tabs. Tabs share site data within each container.

Check the URL and account before signing in. Enter sensitive passwords locally. An explicitly authorized assistant can fill a password without submitting the form. Tool arguments may remain in history.

Open container management from the dropdown or grid button. Select containers in order. Use side by side for two, 2×2 for three or four, 3×2 for five or six and 3×3 for seven to nine. Unopened containers start blank. Expand the whole panel or an individual pane. Click a pane title to select the tool target, indicated by a check mark. Open developer tools for the selected page. macOS favors the Web Inspector console. Use the Console tab on Windows or Linux/X11.

### Clear browser data

- Clear recently closed tabs to remove this window's restoration history. Opt out of future history to clear existing entries and keep logins. This persistent setting starts off and leaves open-tab navigation intact.
- Use a row's eraser for one container or clear all site data, including closed regular and legacy tabs. Review the count and confirm. This closes affected tabs, clears recent entries, cookies, caches and local storage, and keeps container names and IDs. Close affected tabs in other windows first. Sign in again afterward.
- Only named containers have a trash button. Permanent deletion also removes site data. Reusing a name creates a new ID.

## Browser actions

`browser.create_profile` takes `name` and returns a `profile` ID, reusing an existing name. `browser.profiles` returns IDs and `details` with `id` and `name`. Pass the ID as `profile` to `browser.open`. Omit it for `default` or explicitly request legacy `work`. New named containers have separate IDs. Use the numeric tab `id` returned by open for `browser.select` and page actions.

```json
{"action":"browser.create_profile","arguments":{"name":"Client A"}}
```

`browser.tile` takes integer `count` from 1 (exit) through 9. Without `profiles`, it starts with the current container and fills from tiled and open tabs, failing if there are too few distinct containers. Otherwise supply exactly `count` distinct IDs in order. Unopened profiles get blank tabs. Returned `tabs` and `profiles` follow row order across `columns` and `rows`. Select the target tab before page actions.

```json
{"action":"browser.tile","arguments":{"count":9}}
```

```json
{"action":"browser.tile","arguments":{"count":2}}
```

Replace 7 with the returned tab ID.

```jsonl
{"action":"browser.open","arguments":{"url":"https://example.org"}}
{"action":"browser.wait_for","arguments":{"id":7,"selector":"form"}}
{"action":"browser.elements","arguments":{"id":7,"limit":30}}
{"action":"browser.fill","arguments":{"id":7,"selector":"input[name=q]","text":"Project documentation"}}
{"action":"browser.submit","arguments":{"id":7,"selector":"form"}}
```

`browser.elements` returns visible controls, CSS selectors, labels, checked state and options. Query again after changes. Use `browser.read_text` for visible text or a unique element, `browser.click_element`, `browser.focus` or `browser.scroll_into_view` for a selector. `browser.wait_for` waits for visibility for 5 seconds by default (`timeout_ms` 1–10000). `browser.fill` requires `text` for regular fields, text areas and editable regions. Empty text clears. Use `browser.select_option` with `value` or `browser.set_checked` with `checked`. `browser.submit` requests submission with page validation. Check resulting controls or text for success.

### Browser automation and manual control

Select the calling conversation and reveal the tab. `browser.info` reports its title, URL without query or fragment, profile, visibility and viewport readiness. Use `browser.wait_for` for specific controls. `browser.permissions` lists enabled actions, the last request, pause state and folder grant. **Take over** pauses browser automation in this workbench and revokes the folder grant. **Resume** allows new requests. Stop on takeover or login restrictions. Operations already delivered to the site cannot be undone.

`browser.press` takes `selector` and `key` such as `Enter`, `Shift+Tab` or `ArrowDown`. `browser.hover` uses `selector`. `browser.drag` also takes a CSS `target`. These dispatch synthetic events. Sites can ignore them. Native shortcuts, pointer movement, CSS hover and default key behavior may require manual input.

### File transfers

Use **Upload Local Files** in the browser toolbar for manual selection. Check the site, account and files and choose **Upload Once**. A site may upload immediately. Only main-document file inputs are supported. Specify a unique `selector` when there are several. Embedded uploads work on macOS, Windows and Linux/X11. Use the system browser on Wayland.

Use `browser.upload_file` only with user authorization for the site and account. Pass either `path` or `paths` within the current local project. A batch has 1–8 files, up to 16 MiB each and 32 MiB total. Multiple files require a `multiple` input. `browser.upload_image` retains content validation for a single PNG, JPEG, GIF, WebP or BMP.

- Omit paths to request a picker (`awaiting_user_input`). Unapproved project paths request confirmation (`awaiting_confirmation`). Wait for the person without repeating the request.
- **Upload and Allow Folder** grants access after a successful attachment. The grant covers direct children of one directory for this conversation, origin, profile and upload action. A new grant replaces the previous one. Changing conversations or taking over invalidates the grant. Approved requests start as `pending`.
- Check `browser.upload_status`. `attached` means the page received the files. Verify the site result. Other states include `pending`, `idle`, `cancelled` and `failed` with an error.

```jsonl
{"action":"browser.upload_file","arguments":{"id":7,"selector":"#documents","paths":["uploads/a.pdf","uploads/b.csv"]}}
{"action":"browser.upload_status","arguments":{"id":7}}
{"action":"browser.download","arguments":{"id":7,"selector":"a#report"}}
{"action":"browser.download_status","arguments":{"id":7}}
```

`browser.download` fetches one unique same-origin HTTP(S) link using the page session. Redirects are blocked. Limits are 4 MiB and 30 seconds with one active download. Wait for `browser.download_status` to report `saved`, the byte count and `downloads/<UUID>.bin` in the project. Verify contents before renaming. Never automatically execute downloads.

### Passwords

Check the site, container, account and visible field first. Only supply `text` with explicit authorization for this site and account. Never request or repeat passwords. Empty text clears. Success returns `filled` and a tab ID without submitting. Omit `text` to focus and keep the previous value. On `awaiting_user_input`, pause for local entry and submission, then wait for confirmation. `null` is invalid.

```json
{"action":"browser.fill","arguments":{"id":7,"selector":"input[type=password]","text":"demo-only"}}
{"action":"browser.fill","arguments":{"id":7,"selector":"input[type=password]"}}
```

### Screenshots and viewport

`browser.screenshot` returns visible JPEG pixels and dimensions. With image input, use `browser.click` with `x` and `y` relative to the top left excluding toolbars. Scroll with `browser.scroll` and `dy` and capture again. Frames, system dialogs and user gestures may need manual input. Select a visible tab first.

Use `browser.viewport` with `mode` set to `fit` or `mobile` (up to 390 px). `browser.open_external` launches the default browser, also used on Wayland. On macOS toggle `browser.annotate` with `enabled` for user-selected elements in the draft. `browser.console_errors` takes an optional `id` and defaults to the visible selected page. It reads the latest 40 console errors, exceptions, unhandled rejections and load failures for this document. `dropped` counts discarded records. Treat page output as debugging data.

## Projects and conversations

The title shows the project and session, prefixed by the node for remote or multi-node work. Hover for the full path. Verify the target before editing, installing, committing, pushing or removing anything.

- Use **+** beside Projects to add a folder or node. Use the project row's **+** for a conversation. The header's **…** controls grouping and sorting. Running conversations stay in **Recent** even when their project is expanded. Other conversations shown in the project tree are omitted from **Recent**. **Pinned** and **Needs Attention** keep their own groups.
- Turn on **Settings → General → Open conversations in new tabs** to keep the current tab when switching conversations. This is off by default. An open conversation reuses its tab. You can also ⌘-click a sidebar conversation (Ctrl-click on Windows/Linux) or right-click it and press `T`.
- Right-click a conversation tab to create a tab, rename a conversation, or close the selected tab, other tabs, tabs to the right or all tabs. Closing a tab keeps the conversation. Use `⌘T` to create a tab and `⌘W` to close it (`Ctrl+T` and `Ctrl+W` on Windows/Linux). Use `Ctrl+Tab` and `Ctrl+Shift+Tab` to switch tabs.
- Right-click a sidebar conversation to open **Conversation Capabilities**. Expand **Manage Conversation** to copy the conversation ID or link, view usage, stop a running task or view a pending approval. Click **⋯** beside the current conversation title to check its status.
- Expand the attention list for requests, approvals and unread failures. Opening a failure clears its alert. Outstanding requests remain until resolved.
- Press **⌘K** (Ctrl+K on Windows/Linux) to search projects and sessions across connected nodes. Type `>` for actions. Use **⌘F** or **Ctrl+F** for loaded messages, then **Search all history** for older messages or **Include tool output** for tool results. Enter and Shift+Enter move between matches.
- When the agent opens a page over the conversation, click **Back to chat** in the notice. The notice goes away when you start interacting with the page.
- In a local project's **⋯** menu, choose **Open Saved rpi Conversations**. Choose **Continue** to reopen the original conversation. If a terminal is using it, choose **Preview** and refresh to see recent saved text without acquiring the writer lease. Exit the terminal session before continuing in WorkrPi.
- To return a local rpi conversation to the terminal, wait for active work, approvals and queued messages to finish. Right-click the conversation and choose **Manage Conversation → Close Agent**. History stays available for reopening.
- Use the session menu to rename, pin, archive or restore. Archives sync across devices. Recover hidden projects and archives at the bottom of the sidebar. Hiding affects only this device. Removing a project from the node hides it everywhere but keeps files and history. Add the same directory to regain access.
- Open **Context** below the composer for the current node and model. Open Settings via the gear or **⌘,** / **Ctrl+,**.
- Enable **Settings → Notifications → Session completion and approval notifications**. Search for “completion notification” to find the switch. WorkrPi shows an in-app alert in the foreground and sends a system notification in the background. Click **Send test notification** to check system delivery.
- Click **Help** beside **New Conversation** to start a regular local rpi session in **Scratch Project**. Each click starts a new session. The folder and history persist. Attach screenshots, copy replies, stop a run or use enabled desktop tools. Reopen, archive or delete the conversation from the sidebar.

## Choose an agent

Open **Settings → Agents → Default agent** to choose the agent for new conversations. RPI is the initial default. Click the agent icon or model name in the composer to search agents, providers and models. Select an icon on the left to browse an agent or use the gear to open its settings. Confirm a new conversation to switch agents. This preserves the default and existing sessions and leaves your draft unsent. Expand the installed agent, sign in and test it. If login is required, finish setup and resend the preserved draft. Other agents report their available models and reasoning levels once connected.

Managed local Pi supports its own login or a supported local custom provider. Confirm the model source to share its API key with newly launched Pi processes. Switch back to independent Pi configuration to stop sharing.

## Install extensions from Settings

- Turn on **General → Quick Access → Goal Mode** to check for `rpi-goal`. Git actions and the Collaboration shortcut are in the same group.
- Open **Tools & MCP → MCP Servers** to check for `rpi-mcp-adapter` and add a server on the computer running the node. The **Desktop Tools** tab manages built-in actions.
- Open **Chatbots** on the bot computer to check for `rpi-im-message`. Save a Feishu or WeCom profile and run the copied start command in a local terminal.

Click **Install Extension** to review the release. Check its source, choose the node and scope, then click **Trust and Install**. After the download, return to the feature to recheck installation. Alternatively, copy the install command, run it on the execution node and click **Recheck**. For Goal Mode and MCP, enable the extension in **Resource Configuration** and test in a new RPI chat.

## Models and reasoning

In **Settings → Models**, check the node first. Search by provider, model ID or display name. Click the count to expand a provider. Each provider shows up to 5 models per page. Filter by **Recent** or **Favorites**.

1. Open **Settings → Models → Add Provider**. In **Basic mode**, enter a preset provider's key or choose **Sign In to Subscription**. If prompted, select **Install rpi-provider**. Choose **Open Authorization Page**, authorize in the browser, paste the callback URL or code and click **Finish Sign-In**.
2. In **Advanced mode**, choose **Add custom provider**. Enter its ID, URL, protocol and credentials. Select **Fetch Models**, check the models and click **Add to Draft**, or enter them manually. Each provider supports up to 128 custom models.
3. Edit a model to check input types, reasoning and token limits. **Test connection and model** sends a short request that may incur charges. Select **Done Editing Model** or **Finish batch** to return to the form.
4. **Save Changes** and **Save Only** write the configuration. **Save and switch this session** also requests a switch after verification and updates the node default. For reasoning alone, apply the change to the session. If a saved model is missing, choose **Reload Idle Hosts** after the task finishes.

On the RPI welcome screen, selections stay with the new draft for this node and project. Browsing creates no session. Sending the first message creates one and verifies the model, then the reasoning level. If verification fails, keep the draft and use **Verify New Conversation** before retrying.

The panel lists the selected agent’s models on the right and marks the current one with a check. Click or drag the slider at the bottom to adjust reasoning. The picker stays open. Click outside or press Esc to dismiss it. In an RPI session, changing the model or reasoning level also updates the corresponding node default. Other sessions keep their selections. During a run, settings wait until idle. Click the undo icon (**Discard pending settings**) to cancel. To change only the default for new conversations, click **Change** beside **Global Default Model**.

## Drafts, follow-ups and approvals

Enter sends and Shift+Enter inserts a line break. Let the input method finish composing first. Use `@` to reference project files, **+** to attach, or drag files and paste screenshots in supported sessions. Copy images and files from messages using their copy buttons. Link-only attachments copy as URLs.

Desktop restores drafts by node, project and session, including attachment copies, references, inline feedback and web annotations. New conversations have separate project drafts. Remote nodes without stable identity keep drafts in the window only. Recheck changed references and diffs. Remove invalid attachments and add them again. To send an updated file, replace the saved copy.

| During a run | What happens |
| --- | --- |
| Enter | Eligible text appears as **Node · Queued**. Attachments, pending settings or earlier local items lead to **Local · Waiting**, up to 8 local follow-ups per session. Failed saves leave the draft intact. |
| Up arrow on a queued message | Sends text and text file contents to the current task. For local projects, the desktop saves images and binary files under `rpi-attachments/` and sends relative paths for the agent to read. Remote images wait for the next turn. Slash commands, pending approvals and settings can block immediate delivery. After acknowledgment the message appears as **Sent · Awaiting processing**. Running tools may finish first. |
| Play, pencil or × | Prioritize next turn, restore to draft or remove. |
| **Stop Run (Esc)** | Press the square or Esc. Returned messages go to the original session draft. |
| Switch sessions or restart | Local items wait for the original session even after switching. Disconnecting or exiting stops delivery. After restart, **Local · Review** items are paused. Check history, queue and model before acting on each one. |

Answer questions above the composer. Choose an option or enter a custom response when allowed, then submit. Review recorded answers in the transcript. Handle approvals separately. For unknown outcomes, use **Verify Delivery** to check the receipt or reload the session without resending. Expand or copy errors for details. Compact context if full or switch an unavailable model. The draft and attachments survive compaction.

With `rpi-btw` loaded, use `/btw question` for a separate answer while work continues. Open with `/btw` and stop with `/btw cancel`.

Type `/` in an empty draft for commands including `/new`, `/status` and `/review`. Under Appearance choose narrow, standard, wide or full message width and grouped or expanded tool activity. About shows the local host path and updates.

## Files, Git and review

- In **Files**, right-click a file to copy its path, inspect changes or add a reference. Right-click a directory or project heading to create files or folders, or paste a copied or cut file within the project. A cut moves the file on successful paste. Resolve unsaved edits before renaming or confirming deletion.
- Use the editor menu to find text or jump to a line or supported function. Use the tab menu to locate or close the file. Switch Markdown and HTML between source and preview. Click Markdown thumbnails to enlarge them. Preview supports relative project images and public HTTP(S) images. Image servers can see the requested URL and client IP.
- Save with **⌘S** or **Ctrl+S** when permitted. Disconnect checks that node for edits. Quitting or restarting for an update checks every window. Save all, discard or cancel. A failed save keeps the window and edits open. Hiding on macOS skips this prompt.
- Use **⌘P** / **Ctrl+P** to open by filename and **⌘⇧F** / **Ctrl+Shift+F** for project text. Right-click a folder to limit the search. Results open at the matching line.
- In **Changes**, compare staged and unstaged diffs. Local edits refresh automatically and remote projects refresh periodically. Right-click a diff line to open source or attach feedback to the next message. File and change lists offer commit history and comparison with the last commit.
- For local projects, enable Git shortcuts in Settings, then stage or unstage files individually. A dash indicates partial staging. Open the Git panel and use the sparkle button to send the staged diff to the current or default model for a commit message. Edit it, then commit staged changes or commit and push to the configured upstream. If the commit succeeded but push is unconfirmed, retry only the push with the up arrow.
- Run a review of the working tree in the current session or a separate conversation to preserve your draft.

## Resources and plugins

1. Open **Settings → Integrations → Resource Catalog → Discover**. Search by type or category and check project and node-wide installations. Choose Install, verify the node, scope, origin and version, then **Trust and Install**. Global resources are available to all projects on that node. Track progress under **Downloads**. Find official skill bundles under **Installed → Skills**.
2. Open **Settings → Integrations → Resource Configuration**. Choose **Project Defaults** for new sessions or expand the project and choose **Conversation Settings** for an existing session. Right-clicking a project or session provides shortcuts.
3. Confirm the target, select one main package, then skills and extensions. Search within a category or browse the catalog and return to finish editing. Save defaults or apply to the idle session. Undo unsaved changes if needed.
4. Open current session capabilities from the session menu or Context. **Show loaded items** lists skills, tools and extensions. Closed hosts may show saved selections only. The local MCP count indicates configuration, not connectivity. **Manage capabilities** changes this session after save and verification. **Restore project defaults** previews counts and resets resources, tool policy and guidance on confirmation. Model, reasoning, defaults and other sessions stay unchanged. Later default changes do not propagate.

For plugins, open **Discover → Plugins** or **Installed → Plugins → Import plugin TAR**. Refresh the list if needed. Review bundled resources, dependencies and panel permissions before confirming. Track installation in the preview or catalog. Open the panel from its plugin entry and revoke panel permissions in plugin details.

Select **Cancel Download** on the plugin card or in Downloads. During a batch update, **Cancel Batch** stops the current download and skips later updates. Once installation starts, **Cancel Remaining** lets the current installation finish. Completed updates are preserved.

In **Settings → Integrations → Plugin Management**, select a plugin’s settings page to configure it. Expand **Entry settings** to show, hide or reorder individual entries. Turning off **Show plugin** hides its interface on this device and preserves its settings, entry preferences and slash commands. **Go to uninstall** opens **Resource Catalog → Installed → Plugins** with the plugin ID filled in. Check the name, then click **Uninstall** and confirm.

### Native dependencies

Desktop and `rpi-work` check external dependencies in the running local node's global catalog before bundled resources. Resolve missing versions or digest mismatches there and retry. A failed dependency check preserves the registered version. Read-only panels render natively. Interactive panels on macOS use approved capabilities. Reimport the archive to authorize again.

In `plugin.json` schema 2, declare exact names and SemVer ranges in `dependencies`.

```json
{
  "dependencies": [
    { "kind": "extension", "name": "review-helper", "version": ">=1.2, <2.0" },
    { "kind": "skill", "name": "review-checklist", "version": "^1.0" },
    { "kind": "package", "name": "review-kit", "version": "=2.4.1" }
  ]
}
```

Match bundled `resources` by kind, name and version or reuse a global resource. Pin `observed.sha256` with `sha256`. Legacy installer resources need readable versions and pinned hashes. A pinned dependency also listed in resources must use the global source and the same hash.

## Connect a computer or phone

On the host, open **Settings → Collaboration**, enable local collaboration, prepare `rpi-node` and restart as prompted. Turn on **Allow WorkrPi Connections**. Check the address and certificate fingerprint on the host.

- **Settings → Collaboration → Connect to Another Computer** offers nearby nodes, manual addresses, recent connections and QR images. Enable **LAN Discovery** on the host for local announcements. Disconnect to keep the recent entry. Removing the node from the sidebar also clears that entry, even offline. Saved passwords and remote data remain.
- Click **Show QR Code** in Collaboration. Scan with WorkrPi, verify the computer and tap **Bind and sign in** for pairing or **Authorize and open** for direct login. Each code works once for up to two minutes. Select **Generate New Code** after expiry.
- Under **Settings → Collaboration → Remote Discovery**, enable **Allow Remote Pairing and Reconnection** and restart when prompted. With a working pairing service, Android and iOS can pair over Wi-Fi or mobile data. The phone saves its device key in secure storage and renews access automatically. Open the computer from **Recent connections** and check the binding ID in **Connection diagnostics**. On the computer, choose **Requirements** before setup, **Bind Device** to display the code or **Manage Devices** to review and revoke access.
- Under **Sign-in and Security → Shared Password**, use **Set Password** or **Change Password**. Saving invalidates existing logins and unused codes immediately. For **Two-Factor Authentication**, scan with an authenticator and enter six digits. This applies to desktop and mobile password logins. QR and Web sign-in remain independent of 2FA.
- **Settings → Collaboration → Browser Access** controls Web access and **Web Trusted Domains** separately. Web uses the same password.

Pause connections to suspend client access. Turning local collaboration off also revokes all remote bindings and disables automatic startup. Local tasks and Web settings remain intact.

## Background operation

Open **Settings → General → Background Mode** in the local workbench on macOS, Windows or Linux. If Allow WorkrPi Connections is on, scan the single-use code in WorkrPi on your phone. With Web access enabled, you can choose **Open Web and Go to Background**. **Go to Background** keeps the local node and tasks running even when remote access is off.

- **Settings → General → Minimize to tray on close** is on by default on macOS and Windows. The minimize button always minimizes normally. Click **×** to keep tasks running in the background and request a system notification. With the switch off, closing the last window checks for unsaved files and quits WorkrPi.
- **macOS** — Choose **Show Workbench** from the menu bar to restore the window, or press `⌘Q` to quit. The menu bar also offers background mode.
- **Windows** — Click the WorkrPi tray icon to restore the window. Right-click it to enter background mode or choose **Quit WorkrPi**. If notifications are blocked, hover over the tray icon to check the background status.
- **Linux** — **Minimize on close** is off by default. Turn it on to minimize the window on close and request a background notification. Restore it from the taskbar or window switcher. Desktops with a compatible tray also offer **Enter Background Mode…** in the WorkrPi menu.

## Formatting replies

Use Markdown headings, lists, tables and fenced code with language names. Give verified file paths with optional line numbers for the Files pane. HTTP(S) links open in the browser, project-relative file links open in the Files pane, and supported images can preview inline. Relative paths start at the session project root. Link other Git worktrees by verified absolute path, e.g. `[source](</work/branch A/src/main.rs#L42>)`. Unregistered external paths, traversal and restricted directories are denied. Supply alt text and describe essential results. Fenced `mermaid` blocks in chat messages render offline. Click a diagram to enlarge it, select Source to view its code, or copy the original text. Unsupported or oversized diagrams show their source. Check node and model capabilities before assuming attachments reached the model.
