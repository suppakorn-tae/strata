# Strata brand assets

| Folder | What |
|---|---|
| `logo/` | Full logo (layers + "strata"). Tight-cropped, transparent. SVG + PNG at 128 px tall, 256 px tall (@2x) and 1024 px wide |
| `mark/` | Layers mark only, transparent. SVG + 512 px wide PNG |
| `app-icon/` | Dark rounded tile icon (README, GitHub avatar, docs) |
| `web/` | Drop-in files for the site's `public/` folder |

**Colours:** ink `#0d1324` (light) / `#f4f7ff` (dark) · gradient `#f59e0b → #ea580c` · dark background `#0b1020`
**Font:** Nunito ExtraBold (800). In the SVGs the letters are outlines, so no font is needed.

**Family with Nephos:** same ink, background, font, sizes and layout. Nephos is a cloud split by a bolt; Strata is the stack under it: three isometric slabs (one per node layer) split by one straight cut with the same lean as the bolt, ink on the left and an amber → orange gradient on the right, a warm opposite to the Nephos blue → indigo. The slash in the first "a" mirrors the slashed "o" in "nephos". The mark is the same height as the Nephos cloud (y 22.5–72) and its right edge lines up with the cloud (x 82), so both logos keep the same gap between mark and text.

## Website

Copy everything in `web/` to the site's public root, then put this in `<head>`:

```html
<link rel="icon" href="/favicon.ico" sizes="48x48">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
<meta name="theme-color" content="#0b1020">
<meta property="og:image" content="https://YOUR-DOMAIN/og-image.png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta name="twitter:card" content="summary_large_image">
```

`favicon.svg` switches between light and dark with the OS theme.

Logo that follows the site theme:

```html
<picture>
  <source srcset="/brand/strata-logo-dark.svg" media="(prefers-color-scheme: dark)">
  <img src="/brand/strata-logo-light.svg" alt="Strata" height="32">
</picture>
```

For a manual theme toggle, show one or the other with CSS, e.g. `.dark .logo-light{display:none}`.
The SVG ids are unique per file (`sll-`, `sld-`, `sml-`, `smd-`, `st-`), and they don't clash with the Nephos ids (`nll-`, `nld-`, `nml-`, `nmd-`, `nt-`), so you can inline both brands on the same page.
The SVGs use clip paths only (no masks), so they render the same in browsers, Figma, Inkscape and librsvg/cairo.
