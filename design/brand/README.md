# EasyHub brand

The mark is the ribbon EH logo: a blue-purple to teal to orange gradient ribbon
on a dark navy tile. Every app icon in the product comes from the PNG masters in
this folder.

| File | Use |
| --- | --- |
| `easyhub-ribbon-1024.png` | Ribbon alone on transparent: adaptive-icon foreground, splash screens, titanium logo |
| `easyhub-ribbon-tile-1024.png` | Ribbon on the navy rounded tile, transparent corners: desktop, macOS, Windows, Linux icons |
| `easyhub-ribbon-fullbleed-1024.png` | Ribbon on full-bleed navy, no transparency: iOS app icon, PWA icons, mobile source art |
| `easyhub-icon-1024.svg`, `easyhub-icon-foreground-1024.svg`, `easyhub-icon-background-1024.svg`, `easyhub-icon.svg`, `easyhub-mark.svg`, `easyhub-mark-dark.svg`, `easyhub-logo-light.svg`, `easyhub-logo-dark.svg` | Legacy SVG masters of the 2026-12-04 single-path mark. They are no longer the source for app icons; they remain only for the in-app vector mark (`apps/desktop/src/shared/easyhub-mark-path.ts`) and the docs-site logos until those are migrated. |

The three PNG masters are renders of the same approved artwork at 1024x1024. To
change the logo, replace all three at 1024x1024 and regenerate (below); do not
edit a generated icon in place.

## Small sizes

Every tile icon uses `easyhub-ribbon-tile-1024.png`, resampled by area averaging
with premultiplied alpha (the tile master's transparent corners store light RGB,
which must not bleed into the edge pixels). At 16 px the ribbon is about 11 px
wide and still reads as EH; there is no separate pixel-snapped small master any
more. The adaptive foreground fits the ribbon to the 66% safe zone of its canvas.

`generate-brand-icons.mjs` applies this rule and `brand-icons.test.mjs` checks
the committed frames.

## Regenerate

1. The icons that `apps/desktop/scripts/generate-brand-icons.mjs` draws (Node
   only, no dependencies): the Windows `.ico`, the macOS `.icns`, the Linux
   `icons/*.png`, the Android mipmaps, the iOS app icon and the PWA icons.
   `apps/desktop/scripts/brand-icons.test.mjs` fails when the committed files
   differ from its output.

   ```sh
   npm run brand:win --prefix apps/desktop
   ```

2. The remaining rasters and copies (mobile source art, splash screens, the
   public SVGs; needs ImageMagick 7 `magick`):

   ```sh
   design/brand/render-assets.sh
   ```

3. The legacy SVG masters (needs `fonttools`, `skia-pathops` and the
   `InterDisplay-Bold.otf` of [Inter 4](https://github.com/rsms/inter/releases),
   which is not committed):

   ```sh
   python3 -m venv .venv && .venv/bin/pip install fonttools skia-pathops
   .venv/bin/python design/brand/build_logo.py design/brand InterDisplay-Bold.otf
   ```

   The default overlap (1.0) reproduces the committed SVG files byte for byte.

## License

Inter is licensed under the SIL Open Font License 1.1 (`OFL-Inter.txt`); the
outlines of the legacy SVG mark are derived from it. The font binary is not
part of this repository.
