# Visual checks

**English** · [简体中文](ui-style-review.zh-CN.md)

Open the desktop sample with `task desktop -- --sample` and compare the [layout reference](../../design/reui-message-layout/). See [desktop themes and files](../../apps/work-desktop/README.md).

[Flutter tests](../../apps/work-mobile/test/) cover layout, theme, connection and composer. Check keyboards, safe areas, camera permissions and installed icons on target devices.

After changing brand sources or exported icons, run the SVG and platform asset check.

```sh
node tests/e2e/verify-brand-assets.cjs
```

Verify actual windows, launchers and installed apps separately. [Tests](../../tests/README.md) · [Historical Web screenshots and keyboard checks](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/ui-style-review.md)
