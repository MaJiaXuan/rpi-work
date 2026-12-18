# Desktop HTTP access and sharing

**English** · [简体中文](desktop-http.zh-CN.md)

Desktop, HTTP and WebSocket clients share a workspace. `task node` runs a separate upstream workspace.

## Access points

| Endpoint | Default port | Use |
| --- | --- | --- |
| Collaboration | `13031` | Enable under Settings → Collaboration for desktop clients or CLI |
| rpi-web | `13032` | Install a compatible extension under **Settings → Collaboration → Browser Access** |
| App HTTPS | `13033` | Enable collaboration and issue a one-time desktop or phone ticket |

Sharing and Web start disabled without preferences. `sharing.json` and `web-sharing.json` control separate listeners in the data directory. Disabling one ends its authorizations and connections while local work continues. Check bind errors in Collaboration or the [headless readiness report](headless-node.md).

Desktop tasks launch the same window. The installed rpi-web extension serves bundled assets and reads the desktop node's snapshot and events. Closing a browser or disabling Web leaves sessions running. Avoid concurrent owners on the same data directory.

### Continue in a browser

Under **Settings → Collaboration → Browser Access**, save a shared password, turn on **Allow Messages from the Browser**, and enable Web access. The switch defaults to off. Changing it restarts a running Web entrance. Sign in through compatible rpi-web and open sleeping sessions on desktop first. After a reply finishes, send up to 16 KiB of text from the browser and follow the same event stream.

## Configuration

| Environment variable | Purpose |
| --- | --- |
| `RPI_WORK_HTTP_BIND`, `RPI_WORK_HTTP_PORT` | Collaboration listener, initially `0.0.0.0:13031` |
| `RPI_WORK_HTTP_PASSWORD` | Login password, falling back to `RPI_HTTP_PASSWORD` if unset. Required for headless startup |
| `RPI_WORK_HTTP_PUBLIC_URL`, `RPI_WORK_HTTP_ALLOWED_HOSTS` | Public origin and extra Host authorities |
| `RPI_WORK_WEB_ALLOW_PROMPTS=1` | Startup default until the browser message switch is saved. Requires a saved shared password |
| `RPI_WORK_REMOTE_PROJECT_FILE_WRITES=1` | Opt in to authenticated remote editing at startup |
| `RPI_WORK_WEB_LISTEN_PORT` | rpi-web port |
| `RPI_WORK_HTTP_ASSETS`, `RPI_WORK_HTTP_WEB_PORT`, `RPI_WORK_WEB_PUBLIC_URL` | Legacy Web and proxy options |
| `RPI_WORK_APP_TLS_PORT`, `RPI_WORK_APP_TLS_PUBLIC_URL` | App TLS port and reachable HTTPS origin |
| `RPI_WORK_PROJECTS_ROOT` | Absolute project browsing and creation root |
| `RPI_WORK_MOBILE_PROJECT_CREATE_ROOT` | Existing absolute directory where authenticated App HTTPS clients may create projects. The mobile picker starts here and allows creation here and in browsable subfolders. If unset, creation is limited to direct children of the original default folder. Does not grant file editing. |

Binaries inherit process variables. Task also loads `.env.local`. Saved collaboration settings can override listener defaults. Match public URLs to actual access. Host, Origin and password checks apply.

Configure **Web Trusted Domains** and the shared password in Browser Access. Enter comma-separated browser hostnames with optional ports for an existing HTTPS reverse proxy. Domains affect only Web. Desktop opens the local listener. A shared password is required for external Web access.

### Remote files

Enable remote writes and collaboration for existing UTF-8 files up to 1 MiB. Where supported, create files and folders, copy within a project, rename or delete. Name collisions fail. Saves, renames and deletions check the version read. This works over collaboration HTTP and authorized HTTPS. The Web observer remains read-only.

### Authentication and verification

Web signs in separately. Password changes immediately invalidate existing logins and unused codes across clients. Ensure the [QR address and port](node-connection.md#one-time-qr-authorization) are reachable. Run shared owner, QR and realtime cases in [work-node-service tests](../../tests/README.md). [Historical proxy and tray guide](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/desktop-http.md)
