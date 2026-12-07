# Provider logo sources

Each provider adapter owns its runtime `logo.svg`; this file records source and
license attribution only. A family with multiple configs may share the logo in
its own adapter directory. Trademarks remain the property of their respective
owners.

Most vendor marks were copied from
[`@lobehub/icons-static-svg` 1.94.0](https://www.npmjs.com/package/@lobehub/icons-static-svg),
the MIT-licensed static build of [Lobe Icons](https://github.com/lobehub/lobe-icons).
Its license is preserved in [`LICENSE-Lobe-Icons`](LICENSE-Lobe-Icons).

Exceptions and direct sources:

- OpenAI adapters use the backgroundless mark from the
  [OpenAI brand guidelines](https://openai.com/brand/).
- OpenCode uses the mark published by the
  [OpenCode brand page](https://opencode.ai/brand).
- Xiaomi adapters use the compact Xiaomi mark from
  [Simple Icons 16.29.0](https://github.com/simple-icons/simple-icons/blob/16.29.0/icons/xiaomi.svg),
  released under CC0-1.0. The compact mark remains legible at the 17px settings size.
- `gmi/logo.svg` isolates the compact symbol from the inline wordmark on the
  [official GMI Cloud website](https://www.gmicloud.ai/).
- `radius/logo.svg` is a path rendering of the block mark published by the
  [official Radius endpoint](https://radius.pi.dev/).
- `custom/logo.svg` is Kanto Bot's neutral outlined custom-provider glyph.
  `generic-provider.svg` is a separate core fallback used only when a persisted
  provider ID is no longer present in the registry.
