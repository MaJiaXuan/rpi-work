# Clear Blue · Clean SaaS

**English** · [简体中文](clear-blue-saas.zh-CN.md)

[Importable theme](clear-blue-saas.json) · [Theme Design v2](../../docs/guides/theme-design.md)

Open Appearance settings in a compatible client. Import `clear-blue-saas.json`, preview and save. Cancel before saving or switch back later. The theme defaults to light mode and standard density with a matching dark palette. Changes affect this device's appearance only. For modified content use a new ID such as `clear-blue-saas-v2`.

## Design choices

| Element | Values |
| --- | --- |
| Canvas and surface | `#F4F6F8` and `#FFFFFF` |
| Accent and selection | `#2563EB` and `#EFF6FF` |
| Text and secondary text | `#111827` and `#5B6472` |
| Dividers and code | `#E5E7EB` and `#F3F4F6` |
| Fonts | Local humanist and code stacks with system fallbacks |
| Sizes | Body and navigation 14 px, secondary 12 px, title 16 px at 500, messages 16 px at 1.75, code 13 px |
| Radii and spacing | 4, 6, 8, 12 and 16 px with standard 1.0 spacing |
| Controls and touch | 40 and 44 px |
| Shadow and motion | Subtle, 150/200/100 ms with reduced motion support |

The darker secondary color replaces `#9CA3AF` to retain 4.5:1 contrast. Dark mode uses `#93C5FD`. Only components consuming existing tokens change. Layout, metric roles, minimum 1 px borders, focus, status colors, charts, icons and fixed shadows stay under component control. No extra framework, CSS or font download is required.
