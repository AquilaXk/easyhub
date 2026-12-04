#!/usr/bin/env bash
# Renders the brand images that are plain rasters or copies of the SVG masters in this folder.
# Run from anywhere; needs rsvg-convert (librsvg) and ImageMagick 7 (`magick`).
#
# The desktop icons (build/easyhub.ico, easyhub.png, icon.icns, icons/*.png), the Android mipmaps, the iOS
# app icon and the PWA icons are drawn from the same masters by apps/desktop/scripts/generate-brand-icons.mjs
# (pure Node, so a test can check the committed files against it): run `npm run brand:win --prefix apps/desktop`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
ink_color='#0A0A0A'

# Plain copies.
# The favicon and the in-app tile are the app icon itself (mark = 560/1024 of the tile). The bare mark on
# transparent keeps the same proportion: its canvas is widened so the 76-unit ink is 55% of it, centred.
cp "$here/easyhub-icon-1024.svg" "$repo/apps/desktop/src/renderer/public/easyhub.svg"
sed 's/viewBox="0 0 96 96"/viewBox="-21.09 -21.09 138.18 138.18"/' "$here/easyhub-mark-dark.svg" \
  >"$repo/apps/desktop/src/renderer/public/easyhub-logo-titanium.svg"

# Mobile source art (capacitor-assets inputs). The icon is a full-bleed square: the OS rounds it.
assets="$repo/apps/mobile/assets"
rsvg-convert -w 1024 -h 1024 "$here/easyhub-icon-1024.svg" |
  magick png:- -background "$ink_color" -alpha remove -alpha on PNG32:"$assets/icon-only.png"
rsvg-convert -w 1024 -h 1024 "$here/easyhub-icon-foreground-1024.svg" -o "$assets/icon-foreground.png"
rsvg-convert -w 1024 -h 1024 "$here/easyhub-icon-background-1024.svg" |
  magick png:- PNG32:"$assets/icon-background.png"

# Splash screens: the black background with the mark centred, 25% of the shorter side wide.
# Width of the mark's ink inside a 960 px render of the 96-grid master.
ink_width="$(rsvg-convert -w 960 -h 960 "$here/easyhub-mark-dark.svg" | magick png:- -trim -format '%w' info:)"
splash() { # splash <png to rewrite>: same size and channel count as the file it replaces
  local file="$1" width height channels format side
  read -r width height channels < <(magick identify -format '%w %h %[channels]\n' "$file")
  side=$(( (width < height ? width : height) ))
  local mark=$(( side * 25 / 100 * 960 / ink_width ))
  format=PNG32
  [[ "${channels%% *}" == srgb ]] && format=PNG24
  rsvg-convert -w "$mark" -h "$mark" "$here/easyhub-mark-dark.svg" |
    magick -size "${width}x${height}" "canvas:$ink_color" png:- -gravity center -composite "$format:$file"
}
while IFS= read -r file; do splash "$file"; done < <(
  find "$assets" "$repo/apps/mobile/android/app/src/main/res" "$repo/apps/mobile/ios/App/App/Assets.xcassets/Splash.imageset" \
    -name 'splash*.png' | sort
)

echo "brand assets rendered from $here"
