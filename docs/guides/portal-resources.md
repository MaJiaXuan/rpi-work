# Online catalog and native extension installation

**English** · [简体中文](portal-resources.zh-CN.md)

Open **Settings → Integrations → Resource Catalog → Discover**. The executing node queries rpi-portal. Filter by type, category, keyword, sort and page size. Localized fields supply English and Chinese. `lang` currently leaves the response unchanged. Popularity uses stars even for `sort=downloads`.

## Install and use

1. Choose an exact version, HTTPS GitHub source, node and project or global scope. **Trust and Install** authorizes native code. Prebuilt extensions must have one dynamic library. Installers reject runtime sidecars. Versioned releases supply packages and official skill bundles registered as packages. Individual local skills support directory installation.
2. The node rechecks portal identity and fetches in isolated agent and HOME directories. The installer checks platform, ABI, manifest, archive and library hashes. The node validates provenance and staged files before `native_manage` installs under its transaction and use leases.
3. Check **Downloads** and **Installed → Extensions**. Open **Settings → Integrations → Resource Configuration** for project defaults or an existing session. Save the selection and check loaded items, `actual.loadedExtensions`, `modelEffectiveTools` and a real call.

## Download progress and busy resources

**Downloads** shows transfer, verification, installation and catalog readback. The bar shows a percentage when the node reports both byte counts. Otherwise it animates while the task is running. If the catalog service returns HTTP 500, refresh the catalog later.

**Downloaded, waiting to install** means the release passed verification. Let active tasks finish and exit RPI sessions using the project in terminals or editors. For global installations, other projects on the same node can also hold the resource lock.

When native management explicitly reports a lock conflict before writing, the node retries with the same download for up to two minutes. You can cancel while waiting. Once writing begins, wait for catalog readback. If the scope stays busy, release it and use **Review installation** to confirm scope and version again.

## Trust and troubleshooting

Extensions use `install <name> --github <owner/repo> --version <version>` and bundles use `package install <name> --manifest <url>`. Acquisition under `artifacts/portal/acquire-*` preserves existing global CLI extensions. Requests enforce authentication, write markers, Host/Origin and admission. Metadata requests have timeouts, a 1 MiB cap and no redirects. Configure certificates and `HTTPS_PROXY` on the node itself.

macOS ad hoc signing can change the verified release digest. Receipts retain upstream records, `stagedLibrarySha256` and `nativeAdhocResigned`. Local signing does not establish publisher identity. Check compatibility failures before retrying. A timeout or closed page may leave an installation completed. Read the installed catalog and node records first. For newer releases verify source, version and original scope. Local sources support manual update or reinstall.

## API

```text
GET  /api/v1/portal/packages?type=&category=&q=&sort=&lang=&page=1&perPage=24
POST /api/v1/projects/{project}/portal/install
POST /api/v1/portal/downloads/{id}
GET  /api/v1/portal/downloads/{id}
POST /api/v1/portal/downloads/{id}/cancel
```

Submit a structured identity.

```json
{
  "name": "rpi-todo",
  "version": "0.3.4",
  "repository": "https://github.com/pi-rust/rpi-extension",
  "scope": "project",
  "trusted": true
}
```

The response includes `native` and `provenance`. Completion requires `native.success=true` and installed catalog readback.

## Download sources

Override [build defaults](../../config/downloads.json) with matching environment variables on desktop or the installing node. Android accepts overrides at build time.

| Variable | Purpose |
| --- | --- |
| `RPI_PORTAL_URL` | Shared catalog, default `https://rpi.bigfisharc.cn` |
| `RPI_WORK_SKILLS_PORTAL_URL`, `RPI_WORK_EXTENSIONS_PORTAL_URL`, `RPI_WORK_PACKAGES_PORTAL_URL` | Type overrides, blank uses shared |
| `RPI_CDN_BASE_URL` | Extension archives including rpi-node, default `https://assets.bigfisharc.cn` |
| `RPI_WORK_PROVIDER_CDN_URL` | Provider fallback when the general CDN is unset |
| `RPI_GITHUB_DOWNLOAD_PREFIX` | GitHub archive accelerator, default `https://gh-proxy.org/`. Clear to skip the accelerator. |
| `RPI_WORK_PACKAGE_RELEASES_URL` | Package mirror, default `https://github.com` |
| `RPI_WORK_UPDATE_METADATA_URL`, `RPI_WORK_UPDATE_RELEASES_URL` | App releases |
| `RPI_WORK_APP_DOWNLOAD_URL` | Collaboration APK link and QR |
| `RPI_WORK_RUNTIME_METADATA_URL`, `RPI_WORK_RUNTIME_RELEASES_URL` | rpi releases |
| `RPI_WORK_ANDROID_ASSET_REDIRECT_HOSTS` | Comma-separated Android redirect hosts |

Serve `/api/packages` and `/api/packages/<name>`. Under `<owner>/<repo>/releases/download/` provide `<name>-v<version>/release.json` for packages or `v<version>/<name>.json` for skill bundles with adjacent archives.

The node tries the configured package mirror and CDN, then the official CDN. If the official CDN times out, the node can buffer and verify the platform archive before handing it to older hosts with shorter transfer deadlines.

When mirrors fail, the node tries the GitHub accelerator selected in **Settings → Download Network**, then the original release. The manifest must come from the publisher or match the SHA-256 from GitHub. A temporary loopback listener serves this manifest and either redirects declared ZIPs to the accelerator or serves a verified archive. The host still verifies size and digest. Cancelling the download stops the listener.

Download tasks distinguish missing releases, network timeouts, unsupported platforms and verification failures. After correcting the source, select **Review installation**, check the version and scope, then confirm installation.

rpi resolves extension manifests and CDN fallback. Use GitHub Releases metadata and `download/v<version>/<asset>`. Signatures and digests remain required. Catalogs accept HTTP(S). Use HTTPS for releases and mirrors, with loopback HTTP also supported for packages.

## Reproduce

```bash
cargo build -p work-node-service --example portal_workflow
WORK_PORTAL_HOST="$PWD/target/debug/examples/portal_workflow" \
WORK_PORTAL_NATIVE_BIN="/absolute/path/to/reviewed/rpi" \
python3 tests/e2e/portal-install-workflow.py
```

The isolated workflow fetches the current exact `rpi-todo` release from live sources, installs it into a native session and runs `todo add/list` using a deterministic loopback model. Check `Completed`, loaded inventory, tool schema and persistent task content in `artifacts/portal-acceptance/run-*`. [Historical browser run](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/portal-resources.md)
