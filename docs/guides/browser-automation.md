# Sidebar browser automation

**English** · [简体中文](browser-automation.zh-CN.md)

The workbench uses the system WebView for sidebar browser actions. Desktop tools and plugins share the same handlers, settings and visible-page checks. See [Browser automation and manual control](../../apps/work-desktop/agent-extension/src/desktop-docs.md#browser-automation-and-manual-control). Plugins can supply separate engines and site-specific workflows.

## Before running an action

Select the calling conversation on the local node and bring the tab into view. `visible` means the workbench is displaying the pane. `ready` also requires a mounted native view and a nonzero viewport. A background window can report `visible` while `ready` is false. Bring the window forward and check `browser.info` again. Check the result of any previous upload, download or submission before retrying.

## Open a page-bound panel

Use `browser.toolbar` (also accepted as `browser.toolbar.actions`) or `browser.menu` in a v2 plugin. Both require `openPanel` targeting the same plugin's `inspector.tabs`. Toolbar entries also need an `icon` such as `workflow`, `clock` or `chartColumn`. Use session scope. The workbench keeps the page visible and opens the panel below it. Opening the same panel from a regular plugin tab does not bind a page.

The [browser reader example](../../examples/work-plugin-browser-reader/README.md) includes a [manifest](../../examples/work-plugin-browser-reader/plugin.json), [capabilities](../../examples/work-plugin-browser-reader/panels/component.json) and [panel](../../examples/work-plugin-browser-reader/panels/reader.html).

## Capabilities

Declare each capability with `localOnly: true` under `actions` in `panels/component.json`. Users can grant access at installation and revoke it in plugin management. The outer action identifies the declaration. The nested action identifies the workbench operation.

```json
{"type":"call","id":"1","action":"read","arguments":{"action":"browser.read_text","arguments":{"selector":"main"}}}
```

| Capability | Allowed `browser.` actions |
| --- | --- |
| `desktop.browser.observe` | `info` with a title and URL stripped of the query and fragment |
| `desktop.browser.read` | `read_text`, `elements`, `wait_for` |
| `desktop.browser.interact` | `focus`, `fill`, `select_option`, `set_checked`, `click`, `click_element`, `scroll`, `scroll_into_view`, `submit`, `press`, `hover`, `drag` |
| `desktop.browser.navigate` | Same-origin `navigate`, `reload` |
| `desktop.browser.capture` | `screenshot` with a JPEG thumbnail, original `width` and `height`, and `previewWidth` and `previewHeight` |
| `desktop.browser.upload` | `upload_file`, `upload_image`, `upload_status` with user selection and confirmation |
| `desktop.browser.download` | `download`, `download_status` for same-origin links up to 4 MiB, saved to the current project |

The host selects the session, origin, tab, profile and project. It rejects panel-supplied `id`, `path`, `paths`, scripts and undeclared actions. Panels cannot reuse an agent's directory grant. Treat page content as untrusted data. Interactions can trigger real submissions. Grant only the capabilities a trusted plugin needs.

Panel responses are limited to 64 KiB. Narrow the selector or lower `limit` when necessary. Stop calls on manual takeover. Reopen the panel from the page after resuming. Closing or replacing the panel cancels undelivered transfers. Requests already processed by the site cannot be recalled. Plugins manage the lifetime of any separate processes they start.

## Optional engine and verification

The [offline Playwright example](../../examples/work-plugin-playwright/README.md) uses a project-installed browser in a separate process. It checks static pages and `iframe srcdoc` and writes screenshots and JSON without sharing workbench cookies.

```sh
cargo test --locked -p work-plugin-api --test browser_examples --test browser_toolbar
cargo test --locked --manifest-path apps/work-desktop/Cargo.toml -p work-desktop --bin work-desktop -- browser desktop_tools
node tests/e2e/browser-dom.cjs
node tests/e2e/browser-upload.cjs
node --test apps/work-desktop/src/browser_download/page.test.cjs
```

For macOS GUI tests keep the isolated workbench in the foreground. See [test instructions](../../tests/README.md). For manual upload checks use a test site and harmless files. Confirm one upload, then grant directory access. Verify that switching directories, profiles, or taking over and resuming requires confirmation again. Changing pages before answering a pending prompt should cancel that upload.
