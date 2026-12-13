# Nearlane — Brand & Logo Guidelines

## 1. The Mark (`Near Dock`)
- **Idea**: Two nearby rounded device tiles docked diagonally corner-to-corner and fused by an exact C1-tangent bridge — direct local peer-to-peer transfer with zero cloud in between.
- **Versions** (all pure geometric SVG paths, zero `<text>` font dependencies, audited 99–100/100):
  - **App Icon**: `assets/icon.svg` / `assets/icon.png` (Signal Vermilion tile + irradiation-thinned white mark)
  - **Horizontal Lockup**: `assets/brand/nearlane-horizontal-color.svg` (light) · `nearlane-horizontal-dark.svg` (dark) · `-black.svg` · `-white.svg`
  - **Stacked Lockup**: `assets/brand/nearlane-stacked-color.svg` · `nearlane-stacked-dark.svg`
  - **Symbol Only**: `nearlane-symbol-color.svg` · `-black.svg` · `-white.svg` (analytically inset `-2u` for irradiation) · `-small.svg` (16–24 px cut)
  - **Wordmark Only**: `nearlane-wordmark-black.svg` · `nearlane-wordmark-white.svg`

## 2. Clear Space
Maintain a minimum clear zone of **0.5 × tile side** (half the width of one device tile in the symbol, equal to the `x`-height of the wordmark in horizontal lockups) on all four sides. Never crowd the mark with borders, text, or competing icons.

## 3. Minimum Size
| Variant | Screen | Print |
|---|---|---|
| Horizontal Lockup | 108 px wide | 28 mm wide |
| Stacked Lockup | 64 px wide | 18 mm wide |
| Standalone Symbol | 16 px (use `nearlane-symbol-small.svg` at ≤ 24 px) | 5 mm |

## 4. Colour Palette
| Name | HEX | RGB | CMYK (approx.) | Pantone (approx.) | Role & Contrast |
|---|---|---|---|---|---|
| **Signal Vermilion** | `#D93B18` | `217 59 24` | `0 73 89 15` | `172 C` | Primary mark & app-icon tile (`4.58:1` on White; White on Vermilion `4.58:1`) |
| **Vermilion Light** | `#F05432` | `240 84 50` | `0 65 79 6` | `1655 C` | Dark-mode symbol accent (`5.19:1` on Carbon Ink) |
| **Carbon Ink** | `#14161A` | `20 22 26` | `78 70 62 84` | `Black 6 C` | Wordmark, headings, one-colour dark (`18.11:1` on White) |
| **Warm Porcelain** | `#F6F5F0` | `246 245 240` | `2 2 5 0` | `Warm Gray 1 C` | Light hardware surfaces (`4.19:1` with Signal Vermilion) |
| **Pure White** | `#FFFFFF` | `255 255 255` | `0 0 0 0` | — | Reversed symbol on Vermilion / Carbon Ink |

> Pantone and CMYK values are approximations — proof against physical swatches before print production.

## 5. Typography
- **Wordmark**: Bespoke geometric grotesque (`nearlane`), constructed strictly as vector outlines (zero third-party font licence required).
- **UI & Documentation**: Native OS sans-serifs (`SF Pro` / `PingFang SC` on Apple, `Segoe UI Variable` on Windows, `Adwaita Sans` / `Noto Sans CJK` on Linux, `Roboto` on Android) paired with system monospace for CLI and hashes.

## 6. Usage Do's & Don'ts
- **Do** use `nearlane-symbol-white.svg` (irradiation-thinned) on Signal Vermilion or dark surfaces, and `nearlane-symbol-small.svg` for 16–24 px menu bars and favicons.
- **Don't** rotate the mark (it must rise bottom-left to top-right), stretch or squash it, recolour outside the palette, add drop shadows/glows/gradients, separate the two tiles, or re-type the `nearlane` wordmark in a stock font.
