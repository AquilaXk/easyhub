#!/usr/bin/env bash
# Renders the brand images that are plain rasters or copies of the SVG masters in this folder.
# Run from anywhere; needs rsvg-convert and ImageMagick 7 (`magick`).
#
# The desktop icons (build/easyhub.ico, easyhub.png, icon.icns, icons/*.png), the Android mipmaps, the iOS
# app icon and the PWA icons are drawn from the same masters by apps/desktop/scripts/generate-brand-icons.mjs
# (pure Node, so a test can check the committed files against it): run `npm run brand:win --prefix apps/desktop`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
# Tile navy: the middle stop of the bg-grad gradient in easyhub.svg.
ink_color='#0B1224'

# Plain copies. The favicon and the in-app tile are the app icon itself, and the
# titanium logo is the ribbon alone on dark surfaces. Both are real SVGs again:
# the SVG masters are the source, so no raster embedding is needed.
cp "$here/easyhub.svg" "$repo/apps/desktop/src/renderer/public/easyhub.svg"
cp "$here/easyhub.svg" "$repo/docs-site/public/favicon.svg"
cp "$here/easyhub-ribbon.svg" "$repo/apps/desktop/src/renderer/public/easyhub-logo-titanium.svg"
cp "$here/easyhub-ribbon.svg" "$repo/docs-site/src/assets/easyhub-mark.svg"
cp "$here/easyhub-ribbon.svg" "$repo/docs-site/src/assets/easyhub-mark-dark.svg"
# The public relay pages carry the ribbon inline: the Node twin reads its copy, the Rust twin embeds its copy.
cp "$here/easyhub-ribbon.svg" "$repo/apps/relay/lib/logo.svg"
cp "$here/easyhub-ribbon.svg" "$repo/native/core/crates/easyhub-relay/assets/pages/logo.svg"

# Mobile source art (capacitor-assets inputs). The icon is a full-bleed square: the OS rounds it.
assets="$repo/apps/mobile/assets"
rsvg-convert -w 1024 -h 1024 "$here/easyhub.svg" |
  magick png:- -background "$ink_color" -alpha remove -alpha off PNG32:"$assets/icon-only.png"
rsvg-convert -w 1024 -h 1024 -o "$assets/icon-foreground.png" "$here/easyhub-ribbon.svg"
magick -size 1024x1024 "canvas:$ink_color" PNG32:"$assets/icon-background.png"

# Splash screens: the navy background with the ribbon centred, 25% of the shorter side wide.
# Width of the ribbon's ink inside a 1024 px render of the ribbon master.
ink_width="$(rsvg-convert -w 1024 -h 1024 "$here/easyhub-ribbon.svg" | magick png:- -trim -format '%w' info:)"
splash() { # splash <png to rewrite>: same size and channel count as the file it replaces
  local file="$1" width height channels format side
  read -r width height channels < <(magick identify -format '%w %h %[channels]\n' "$file")
  side=$(( (width < height ? width : height) ))
  local mark=$(( side * 25 / 100 * 1024 / ink_width ))
  format=PNG32
  [[ "${channels%% *}" == srgb ]] && format=PNG24
  rsvg-convert -w "${mark}" -h "${mark}" "$here/easyhub-ribbon.svg" |
    magick -size "${width}x${height}" "canvas:$ink_color" png:- -gravity center -composite "$format:$file"
}
while IFS= read -r file; do splash "$file"; done < <(
  find "$assets" "$repo/apps/mobile/android/app/src/main/res" "$repo/apps/mobile/ios/App/App/Assets.xcassets/Splash.imageset" \
    -name 'splash*.png' | sort
)

echo "brand assets rendered from $here"
