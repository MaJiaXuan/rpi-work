# Rust development package snapshot

**English** · [简体中文](rust-development-package.zh-CN.md)

Export installed Rust skills and explicitly listed development extensions to a new directory, leaving global resources intact.

```bash
python -B tools/dev/package-rust-environment.py --output target/rust-development-export-v4
```

Install from `rust-development/`. `selection.json` selects the project main package and tools. `checksums.json` lists file hashes and sizes. The ZIP and `archive.json` are for transport. The recorded Windows x64 snapshot contains 18 DLLs, 27 skills and 72 files (32,229,968 bytes). Dioxus uses the canonical frontmatter name `dioxus-knowledge-patch` even if the registry is stale.

The snapshot excludes credentials, model settings, history, toolchains, SDKs, caches and external services. `environment.json` and `rust-toolchain.toml` describe requirements. Check native ABI, platform and licenses before distribution.

## RustFS download

[Windows x64 ZIP](https://origin-assets.bigfisharc.cn/rpi-package/releases/rust-development-v1.0.0/rust-development-1.0.0-windows-x64.zip) · [SHA-256](https://origin-assets.bigfisharc.cn/rpi-package/releases/rust-development-v1.0.0/rust-development-1.0.0-windows-x64.zip.sha256) · [Checksums](https://origin-assets.bigfisharc.cn/rpi-package/releases/rust-development-v1.0.0/checksums.json) · [Selection](https://origin-assets.bigfisharc.cn/rpi-package/releases/rust-development-v1.0.0/selection.json)

The public RustFS proxy serves `s3://assets/rpi-package/releases/rust-development-v1.0.0/rust-development-1.0.0-windows-x64.zip` (14,405,693 bytes). Expected digest follows.

```text
8b27cd22d36ceb10071ce071aafe504d3a12d6382b9039e945ab224557ab8291
```

## Install and select

Extract and verify archive and file checksums first. Run in an isolated target project with an independently verified compatible binary. This creates `.rpi/packages`. Supply the canonical directory instead of an archive or JSON metadata.

```bash
rpi package install rust-development --scope project --path /absolute/export/rust-development --version 1.0.0
rpi package inspect rust-development --scope project
rpi --resource-config /absolute/export/selection.json
```

## Verify

Test export without starting native processes.

```bash
python -B -m unittest discover -s tests/unit -p test_rust_environment_package.py -v
```

For CLI/RPC use a separately trusted digest and fresh output directory.

```bash
python -B tests/e2e/rust-development-package.py \
  --native /absolute/trusted/rpi.exe \
  --native-sha256 TRUSTED_SHA256 \
  --export target/rust-development-export-v4 \
  --output target/rust-development-smoke-new
```

The runner checks the digest before launch, verifies copied files and receipts, creates an isolated RPC session with `--resource-config`, then checks `get_resource_state` for the package, all DLLs and skills, no skill diagnostics and 33 effective tools. A loopback SSE fixture records instructions and schemas and requests `read`, `code_lens` Cargo check and `codemode` catalog calls. Verify results and final message, reopen with a new hostId and the same session binding, then shut down. Inspect result, install, inspect, loaded and reopened JSON, events and requests in the output directory.

## Historical evidence

The standalone smoke binary used this digest.

```text
57620789e5d49e9c65b369ac9a8d6063c88b703a9049322832f5c4dd3317b718
```

The integrated `tests/e2e/native-resource-workflow.py` and `crates/transport/work-node-service/examples/resource_workflow.rs` require this separate pin.

```text
77a9f89d61aadab02f9799ac6cd69fb194258f7369f195d553e8733f29ded4dc
```

The trusted artifact for the latter was unavailable. Service/UI validation remains outstanding. Loaded libraries and schema visibility alone cannot establish other tool behavior, provider access, codegraph, MCP, mobile or platform compatibility.
