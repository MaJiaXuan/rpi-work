# Discover, install and select packages

**English** · [简体中文](curated-packages.zh-CN.md)

1. Search for packages, skills or extensions under **Settings → Integrations → Resource Catalog → Discover**. [Release sources](portal-resources.md)
2. Choose Install, the node and global or project scope. Recheck origin and version after any change. Choose **Trust and Install**.
3. Check **Downloads** and verify version and target in **Installed**. Refresh before retrying after a lost receipt.
4. Under **Settings → Integrations → Resource Configuration**, use **Project Defaults** for future conversations. For an existing session expand the project, open **Conversation Settings**, save the main package, skills and extensions and check loaded capabilities.

## Legacy curated catalog

[Historical Web instructions](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/curated-packages.md) cover an earlier embedded catalog. Version 1.0.0 shipped `rpi-work-base`, `rpi-work-developer` from `assets/packages/{base,developer}` and standalone `work-basics` from the base skill. Content was fixed Markdown without network refresh, arbitrary sources, dynamic libraries, scripts or automatic upgrades.

`PackageBundle` JSON transports metadata, ordered sources and digest for review. Install from the canonical source directory. Browser download requests do not prove local persistence. Historical Chromium checks exclude WebView2 and Android.

### Identity and lifecycle

`acquired` means an exact observed source tree under `<node-data>/shipped/1.0.0/<name>` shared across authorized projects. Check installation scope, session selection, actual loading and model visibility separately. Distribution SHA-256 covers compact `serde_json` serialization of `(manifest, sources)` in path order. Native `recordedDigest` covers a different tree. Neither authenticates a publisher. Conflicting or extra bytes block acquisition without replacing contents. Explicit acquisition can fill missing matching files. Bump versions for changes.

Typed `NodeApi` methods `package_catalog`, `package_bundle`, `package_acquire` and `package_install` share the owner. Legacy implementations may report Unsupported. GET `/api/v1/projects/{id}/packages` lists resources. POST `/bundle` or `/acquire` with `PackageRef`, or `/install` with `PackageInstall`, under that path. Existing authentication, Host/Origin, sharing and write admission apply. Supply exact versions and digests only.

Limits are 64 files, 1 MiB total, 256 KiB each, 240-byte paths and 12 levels. Traversal, hidden paths, platform aliases, conflicts, links and special files fail. Retained blocking workers hold admission and lifecycle leases until exit even after disconnect. Installation checks contents and consent again before `native_manage` handles transactions, use leases and receipts. External writers and abrupt failure remain outside these guarantees.

### Verify

```sh
cargo test --locked -p work-node-runtime --lib workspace::packages
cargo test --locked -p work-node-service --test package_distribution
cargo test --locked --manifest-path apps/work-desktop/Cargo.toml
```

[Unix distribution checks](../../tests/support/unix-package-distribution.py) · [Native resource checks](native-resource-authoring.md#reproduction-and-evidence)
