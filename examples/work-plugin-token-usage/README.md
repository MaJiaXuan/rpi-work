# Token usage

**English** · [简体中文](README.zh-CN.md)

Import the [archive](token-usage-1.0.1.tar) in plugin settings, approve usage permissions and open **Token usage** at the bottom of the home sidebar. Both dates are inclusive in local time. The dashboard groups records by node, session, provider and model. Missing values display as a dash. Check historical coverage above the results.

Install from the CLI if preferred.

```sh
rpi-work install examples/work-plugin-token-usage/token-usage-1.0.1.tar \
  --grant-panel desktop.usageNodes --grant-panel desktop.queryUsage
```

The panel in `panels/client/usage.mjs` loads bundled labels via `panels/client.json`. After edits rebuild at the repository root.

```sh
python3 examples/work-plugin-token-usage/package.py \
  examples/work-plugin-token-usage/token-usage-1.0.1.tar
```
