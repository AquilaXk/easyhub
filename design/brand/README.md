# EasyHub brand

The mark is Inter Display Bold's own `e` (mirrored) and `h`, joined on the shared `h` stem. Every image in the
product comes from the SVG masters in this folder.

| File | Use |
| --- | --- |
| `easyhub-icon-1024.svg` | App icon: black rounded tile, white mark (desktop, macOS, Windows, Linux) |
| `easyhub-icon-foreground-1024.svg`, `easyhub-icon-background-1024.svg` | Android adaptive icon layers (mark inside the 66% safe zone) |
| `easyhub-icon.svg` | 32-grid variant for the 16 and 24 px frames: mark at 73% of the tile, `h` stem on whole pixels |
| `easyhub-mark.svg`, `easyhub-mark-dark.svg` | Mark only, black ink for light surfaces and white ink for dark ones |
| `easyhub-logo-light.svg`, `easyhub-logo-dark.svg` | Mark and wordmark |

The wordmark and the mark are outlines: nothing loads a font at runtime.

## Small sizes

Every tile icon of 32 px and up uses `easyhub-icon-1024.svg`: the mark is 55% of the tile wide. At 16 and 24 px that
leaves a mark about 9 px wide, too small to read, so those frames use the hand-snapped `easyhub-icon.svg` instead
(the way Ghostty and VS Code ship separate small frames):

- Windows `.ico`: the 16 and 24 frames. Linux `icons/16x16.png` and `icons/24x24.png`: the same frames.
- macOS `.icns`: the 16 px slot (`icon_16x16`) only, on the full canvas without the 824/1024 inset. `icon_16x16@2x` is a
  32 px frame and stays on the master.
- At 16 px the grid scale is exactly 1/2: the stem is 2 px wide, edges on pixel boundaries. At 24 px the stem is 3 px; the
  outline is shifted by half a pixel so its left edge and the baseline land on whole pixels.

`generate-brand-icons.mjs` applies this rule (`SMALL_SIZES`) and `brand-icons.test.mjs` checks the committed frames.

## Regenerate

1. The masters (needs `fonttools`, `skia-pathops` and the `InterDisplay-Bold.otf` of
   [Inter 4](https://github.com/rsms/inter/releases), which is not committed):

   ```sh
   python3 -m venv .venv && .venv/bin/pip install fonttools skia-pathops
   .venv/bin/python design/brand/build_logo.py design/brand InterDisplay-Bold.otf
   ```

   The default overlap (1.0) reproduces the committed files byte for byte.

2. The icons that `apps/desktop/scripts/generate-brand-icons.mjs` draws (Node only, no dependencies): the Windows
   `.ico`, the macOS `.icns`, the Linux `icons/*.png`, the Android mipmaps, the iOS app icon and the PWA icons.
   `apps/desktop/scripts/brand-icons.test.mjs` fails when the committed files differ from its output.

   ```sh
   npm run brand:win --prefix apps/desktop
   ```

3. The remaining rasters and copies (public SVGs, mobile source art, splash screens; needs `rsvg-convert` and
   ImageMagick 7):

   ```sh
   design/brand/render-assets.sh
   ```

## License

Inter is licensed under the SIL Open Font License 1.1 (`OFL-Inter.txt`); the outlines of the mark are derived
from it. The font binary is not part of this repository.
