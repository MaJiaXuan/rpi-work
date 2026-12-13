# Theme Design v2

**English** · [简体中文](theme-design.zh-CN.md)

Themes are device preferences. Desktop applies colors, conversation and code sizes and message line height, preserving other v2 fields. Rendering support varies by client.

## Import and export

Download the [Codex Reading example](../../examples/themes/codex-reading.json). In Settings → Appearance choose theme import and select the JSON. It applies and saves immediately. Switch to another saved theme at any time. Export includes the definition, mode and density. Change `theme.id` for a new design. Conflicting content for an existing ID and built-in overrides are rejected. Mobile uses device appearance settings.

## Format and compatibility

- `kind: "rpi-work-theme"`, `schemaVersion: 1` retains legacy palette, `font`, `headingFont` and `shape` without automatic upgrades. Omit `design`.
- Version 2 requires complete `theme.design` as well as legacy descriptions. Design values take precedence. Unknown fields and versions fail validation. Desktop stores preferences and custom themes in `settings.json`. Valid saved selections survive upgrades.

### Tool rendering

`theme.design.toolRendering` accepts `simple` and `detailed`. Historical Web simple mode uses a compact expandable summary with copyable output. Detailed mode shows parameters and results as cards. Desktop preserves the field during export.

Local choice overrides theme, then falls back to simple. Following the theme clears the override. Simple is omitted on export. Full themes can specify `preferredToolRendering` and appearance preferences can specify `toolRendering`. Omission restores theme behavior. Nulls and arbitrary strings are invalid. Older binaries may lack these fields. This example imports preferences only.

```json
{"schemaVersion":1,"kind":"rpi-work-appearance","preset":"codex","mode":"light","density":"standard","toolRendering":"detailed"}
```

The original renderer shares a `details` node across modes, preserving expansion and drafts. Cancel or Esc restores settings. Choices never authorize actions or replace results, failures, plans or approvals.

### Typography

| Field | Accepted values |
| --- | --- |
| `bodyFont`, `headingFont`, `codeFont` | `system`, `humanist`, `code`, `serif` |
| `scale` | 0.85–1.5 |
| `bodySize`, `navSize`, `assistSize` | Integer pixels 12–22, 11–20, 10–18 respectively |
| `titleSize`, `messageSize`, `codeSize` | Integer pixels 16–32, 12–24, 10–20 |
| `bodyLineHeight`, `messageLineHeight` | 1.3–2.2 |
| `bodyWeight`, `headingWeight` | 300–800 in steps of 50 |

Multiply role sizes by scale. Other small text uses `--type-scale`. Semantic emphasis remains independent. Fixed local stacks favor system UI, Inter, Cascadia Code/SFMono/Menlo/Consolas or Georgia with local CJK fallbacks. Arbitrary family strings and font URLs are rejected.

### Geometry

- `spacingScale` ranges from 0.75 to 1.5. Multiply pixel spacing by this and density (1 standard, 0.86 compact).
- `radii` holds five nondecreasing integers from 0 to 32 px for xs through xl.
- `controlHeight`, `hitSize` and `borderWidth` use integer pixels 32–56, 44–64 and 1–3 respectively.
- Compact mode subtracts 1 px from message text and 5 px from controls without rewriting exports. Avatar shapes, pills, icons and layout widths remain component decisions.

### Shadows and motion

`shadow` accepts `none`, `subtle`, `soft` and `lifted`. Focus indication remains independent. `motion.fastMs`, `normalMs` and `pressMs` are integers 0–600. Fast cannot exceed normal. Zero means immediate. System reduced motion disables transitions, animation and smooth scrolling.

## Historical Web rendering and accessibility

Typed values map to CSS variables and `data-tool-rendering`. Reject raw CSS, selectors, scripts, handlers, URLs and remote assets. Keep phone inputs at least 16 px and primary targets at least 44 px. Secondary model controls use 32 px, tracking and stats 28 px. Keep modal actions separate from scrolling content. Preserve 4.5:1 text contrast and semantic status colors.

Clear old tokens before switching. Version 2 derives `message-line-height` and `reading-line-height` from `messageLineHeight`. Legacy reading defaults are 1.55 and 1.7 for Codex. Layout and safe areas belong to components. Web uses `viewport-fit=cover`, `100dvh` and system safe-area insets. Android consumes bars, cutouts and IME insets once. Allow short composer scrolling. Tool icons use 12 px lines with accessible labels, feedback and full-size touch targets. Preserve readable parameters, commands and errors.

[Historical guide](https://github.com/pi-rust/rpi-work/blob/2246984681e9185f04d7ac342f195f4b878b78c2/docs/guides/theme-design.md) · [Contract](../../crates/client/work-viewmodel/src/theme/theme_contract.rs) · [Desktop](../../apps/work-desktop/README.md) · [Flutter tests](../../apps/work-mobile/test/theme_ui_test.dart) · [Run checks](../../tests/README.md)
