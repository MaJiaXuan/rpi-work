# Application updates

**English** · [简体中文](automatic-updates.zh-CN.md)

Get desktop archives and the Android APK from the [latest stable release](https://github.com/pi-rust/rpi-work/releases/latest).

## Desktop

Desktop verifies `workrpi-update.json` against `workrpi-update.json.sig` with the built-in Ed25519 public key. It downloads `WorkrPi-<platform>-<architecture>` for your system and checks SHA-256. Manual installs use the same archive. In-place updates retain the installed executable or app name. New clients also read historical signed manifests.

**Version v0.1.56 and earlier** require one manual upgrade on macOS, Windows and Linux after the manifest rename. Quit, download, extract and reopen. Settings and sessions persist and automatic updates resume.

## Flutter Android

Check from pairing or Workbench Settings → App Updates. The client verifies SHA-256, package, version and signature before Android requests installation confirmation. Uninstall temporary-signed builds before installing the stable APK.

## Update sources

In desktop download network settings override metadata and release URLs, APK, host, catalogs by resource type, release sources, extension mirrors, plugin index and API, agent npm registry and help links. Blank fields use defaults. On Android save metadata, release directory, CDN root and GitHub accelerator under app update addresses.

Metadata, manifests and archives try `assets.bigfisharc.cn` then GitHub. Choose `gh-proxy.org`, `gh-proxy.com`, custom HTTPS or direct GitHub. Managed rpi uses GitHub for version and digest when CDN `latest.json` is missing. Agent downloads try the configured registry, `registry.npmmirror.com` and `registry.npmjs.org`.

Catalogs default to `rpi.bigfisharc.cn` and archives prefer the regional mirror. The release API fills plugin index gaps. Desktop supports HTTP, HTTPS, SOCKS5 and SOCKS5H proxies. Resources use destination node settings. Apps use their own update settings.

Desktop saves URL keys from [downloads.json](../../config/downloads.json) in `settings.json` under `updateNetwork.urls` ahead of process and build variables. Local CLI plugin commands prefer `--source` and saved custom sources over desktop settings. For headless deployments use environment variables.

```env
RPI_WORK_UPDATE_METADATA_URL=https://assets.bigfisharc.cn/rpi-work/releases/latest.json
RPI_WORK_UPDATE_RELEASES_URL=https://assets.bigfisharc.cn/rpi-work/releases
```

Versioned files use `download/v<version>/<file>` and APK QR links use `latest/download/` with aliases for old and new names. [Build, signing and CDN publishing](ci-builds.md#rustfs-cdn-mirror)
