# EasyHub brand

The mark is the ribbon EH logo: a blue-purple to teal to orange gradient ribbon
on a midnight navy squircle tile. Every app icon in the product comes from the
SVG masters in this folder.

| File | Use |
| --- | --- |
| `easyhub.svg` | The tile master: ribbon on the navy squircle, transparent corners. Desktop, macOS, Windows, Linux icons, favicon, mobile source art. |
| `easyhub-ribbon.svg` | The ribbon alone on a transparent canvas (same gradients, no tile). Adaptive-icon foreground, splash screens, titanium logo, docs-site mark, in-app marks and relay public pages. |

The two ribbon masters are the same approved artwork: `easyhub-ribbon.svg` is
`easyhub.svg` with the tile and rim removed. The docs-site header logos
(`docs-site/src/assets/easyhub-logo-light.svg` and `easyhub-logo-dark.svg`)
pair the ribbon master with the EasyHub wordmark. To change the logo, edit the
SVGs and regenerate (below); do not edit a generated icon in place.

## How the masters are rendered

`apps/desktop/scripts/generate-brand-icons.mjs` renders the SVG masters in
pure Node (no rsvg-convert, no ImageMagick), so
`apps/desktop/scripts/brand-icons.test.mjs` can check the committed icons
against a fresh render on any machine, including CI. Its SVG parser
(`apps/desktop/scripts/brand-svg.mjs`) is shared with the ribbon data
generator. The renderer supports
only the SVG subset the masters use — `linearGradient` (`userSpaceOnUse`),
rounded `rect` (fill or stroke), `path` (`M`/`L`/`C`/`A`/`Z`, absolute,
nonzero fill, gradient fill or stroke) and one rounded-rect `clipPath` — and
fails closed on anything else. If a master starts using a feature outside
that subset, extend the renderer first; do not silently drop the element.

`render-assets.sh` (below) uses `rsvg-convert` for the remaining rasters, so
its outputs and the generator's outputs must show the same artwork; if they
ever disagree, the SVG master is the source of truth.

## Small sizes

Every icon is rendered from the SVG at 2048 px (2x supersampled) and
area-averaged down. At 16 px the ribbon is about 11 px wide and still reads
as EH; there is no separate pixel-snapped small master any more. The adaptive
foreground fits the ribbon to the 66% safe zone of its canvas, measured from
the ribbon paths' own bounds.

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

   The in-app ribbon geometry and gradients (`apps/desktop/src/shared/easyhub-ribbon.ts`)
   are generated from `easyhub-ribbon.svg` by the same Node-only SVG parser.
   `ribbon-mark.test.mjs` fails when the committed module differs from the master.

   ```sh
   npm run brand:ribbon --prefix apps/desktop
   ```

   The loopback sign-in callback logo
   (`native/core/crates/easyhub-core-api/assets/login-logo.svg`) is the ribbon
   master byte for byte, synced by `generate-login-logo.mjs`;
   `login-logo.test.mjs` fails when it drifts.

   ```sh
   npm run brand:login --prefix apps/desktop
   ```

2. The remaining rasters and copies (mobile source art, splash screens, the
   public SVGs, the docs-site mark copies; needs `rsvg-convert` and ImageMagick
   7 `magick`):

   ```sh
   design/brand/render-assets.sh
   ```

## License

Inter is licensed under the SIL Open Font License 1.1 (`OFL-Inter.txt`); the
outlines of the EasyHub wordmark in the docs-site header logos are derived
from it. The font binary is not part of this repository.
