---
title: Brand
description: Igris's palette, wordmark, icon, and terminal look, and how to use them.
---

# Brand

Igris is a lieutenant for your coding agents: reliable, discreet, and warm. The brand says the same with a dark, warm palette and a pixel wordmark that looks the same as SVG on the web and as block characters in the terminal.

The files are in [assets/brand/](../assets/brand/). The SVGs are generated from the pixel grids in `xtask/src/brand.rs`: change the grid, then run `cargo xtask docs`. `cargo xtask docs --check` fails when they are stale. The PNG icons and `favicon.ico` are rendered from `igris-icon.svg` at whole multiples of its 16-pixel grid.

## Palette

The palette is named Braise (ember). Contrast is the WCAG ratio against the background `#15110E` and the surface `#211A15`; 4.5 is the minimum for body text, 3 for large text and symbols.

| Role | Hex | On background | On surface | Use |
| --- | --- | --- | --- | --- |
| Background | `#15110E` | | | pages, terminal previews |
| Surface | `#211A15` | | | panels, code blocks |
| Line | `#3A2E24` | 1.43 | 1.30 | borders and rules only, never text |
| Shadow | `#5A3F26` | 1.94 | 1.78 | hard pixel shadows and dither only, never text |
| Text | `#EFE3CF` | 14.81 | 13.54 | body text, the wordmark's letters |
| Muted | `#A8957D` | 6.49 | 5.94 | secondary text, hints, paths |
| Amber | `#F0A640` | 9.15 | 8.37 | the ember, the thing to act on, links |
| Hot amber | `#FFD38A` | 13.36 | 12.21 | the ember's core, rare highlights |
| Ember red | `#D8663F` | 5.27 | 4.82 | errors and refusals only |
| Green | `#A9C46F` | 9.67 | 8.84 | success |

On a light background the letters are `#15110E` (18.78 on white) and the ember `#C27A1E` with a `#E09A3A` core. The ember is a mark, not text, so its lower contrast on white (3.44) is accepted.

## Wordmark

![The igris wordmark](../assets/brand/igris-wordmark.svg)

- The word `igris` in lowercase pixel letters with 2-pixel stems, on a 12-row grid. The dot of each `i` is an ember: amber with a hot-amber corner. That ember is the one detail that makes the wordmark Igris's.
- `igris-wordmark.svg` is for dark backgrounds, `igris-wordmark-light.svg` for light ones. Neither has a background of its own.
- Clear space: at least the width of one ember (2 grid pixels) on every side.
- Minimum size: 24 pixels tall on screen. Scale by whole multiples of the grid when you can (120, 240, 360 pixels wide), so the pixels stay square.
- Do not redraw it in a font, outline it, add gradients, shadows, or glows, recolor the ember, or put the dark variant on a light background.

## Icon

![The igris icon](../assets/brand/igris-icon-192.png)

The `i` alone with its ember, on the dark background: favicon, app icon, avatar. Files: `igris-icon.svg`, `igris-icon-32.png`, `igris-icon-192.png`, `igris-icon-512.png`, `favicon.ico` (16, 32, and 48 pixels). Use it below 24 pixels and wherever the wordmark does not fit.

## In the terminal

The CLI follows these rules as its screens are reworked.

- **Banner.** The wordmark in half-block characters (`▀ ▄ █`), 24 columns by 6 lines, with the version and the tagline. Only on welcome screens: interactive `igris setup` and `igris --version`. Never when the output is not a terminal.
- **Text.** Everything else is plain text, and the name is written `igris`. No large ASCII lettering for headings.
- **Color roles.** Amber marks the thing to act on: a command to run, the selected item, a question. Muted is for hints, paths, and detail; green for success; ember red for errors and refusals; the text color otherwise. At most one amber element per line.
- **Symbols.**

  | Symbol | Meaning | Plain fallback |
  | --- | --- | --- |
  | `◆` | done or healthy | `*` |
  | `◇` | waiting or needs attention | `o` |
  | `✕` | failed or refused | `x` |
  | `›` | selection cursor | `>` |
  | `[■]` / `[ ]` | toggle on / off | `[x]` / `[ ]` |
  | `→` | a value changing to another | `->` |

- **Interaction.** In an interactive terminal, a choice is offered as a selector (arrows, space, enter); the same choice is always available as flags. Previews come before writes.
- **Without color.** Color is off with `NO_COLOR` or `--no-color`, and when the output is not a terminal. Terminals with true color get the exact palette; others get the nearest 256-color values, or none. Everything reads without color.

## On the web

- Headings in Silkscreen and text and code in IBM Plex Mono, both under the SIL Open Font License; the system monospace as fallback.
- 2-pixel borders, solid offset shadows in the Shadow color, square corners. No blur, no soft gradients; the only texture is a pixel dither.
