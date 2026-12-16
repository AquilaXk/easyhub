#!/usr/bin/env bash
# Renders the brand images that are plain rasters or copies of the PNG masters in this folder.
# Run from anywhere; needs ImageMagick 7 (`magick`).
#
# The desktop icons (build/easyhub.ico, easyhub.png, icon.icns, icons/*.png), the Android mipmaps, the iOS
# app icon and the PWA icons are drawn from the same masters by apps/desktop/scripts/generate-brand-icons.mjs
# (pure Node, so a test can check the committed files against it): run `npm run brand:win --prefix apps/desktop`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
# Tile navy: the most common opaque RGB of easyhub-ribbon-tile-1024.png.
ink_color='#0D1427'

# Plain copies. The favicon and the in-app tile are the app icon itself, and the
# titanium logo is the ribbon alone on dark surfaces. SVG consumers (the desktop
# favicon, the mobile build-web copy, the relay static gate) still expect .svg
# files, so these are wrappers embedding the raster masters.
tile_png="$(magick "$here/easyhub-ribbon-tile-1024.png" -resize 256x256 png:- | base64 | tr -d '\n')"
printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><image width="1024" height="1024" href="data:image/png;base64,%s"/></svg>\n' "$tile_png" \
  >"$repo/apps/desktop/src/renderer/public/easyhub.svg"
ribbon_png="$(magick "$here/easyhub-ribbon-1024.png" -resize 256x256 png:- | base64 | tr -d '\n')"
printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><image width="1024" height="1024" href="data:image/png;base64,%s"/></svg>\n' "$ribbon_png" \
  >"$repo/apps/desktop/src/renderer/public/easyhub-logo-titanium.svg"

# Mobile source art (capacitor-assets inputs). The icon is a full-bleed square: the OS rounds it.
assets="$repo/apps/mobile/assets"
cp "$here/easyhub-ribbon-fullbleed-1024.png" "$assets/icon-only.png"
cp "$here/easyhub-ribbon-1024.png" "$assets/icon-foreground.png"
magick -size 1024x1024 "canvas:$ink_color" PNG32:"$assets/icon-background.png"

# Splash screens: the navy background with the ribbon centred, 25% of the shorter side wide.
# Width of the ribbon's ink inside a 1024 px render of the ribbon master.
ink_width="$(magick "$here/easyhub-ribbon-1024.png" -trim -format '%w' info:)"
splash() { # splash <png to rewrite>: same size and channel count as the file it replaces
  local file="$1" width height channels format side
  read -r width height channels < <(magick identify -format '%w %h %[channels]\n' "$file")
  side=$(( (width < height ? width : height) ))
  local mark=$(( side * 25 / 100 * 1024 / ink_width ))
  format=PNG32
  [[ "${channels%% *}" == srgb ]] && format=PNG24
  magick "$here/easyhub-ribbon-1024.png" -resize "${mark}x${mark}" png:- |
    magick -size "${width}x${height}" "canvas:$ink_color" png:- -gravity center -composite "$format:$file"
}
while IFS= read -r file; do splash "$file"; done < <(
  find "$assets" "$repo/apps/mobile/android/app/src/main/res" "$repo/apps/mobile/ios/App/App/Assets.xcassets/Splash.imageset" \
    -name 'splash*.png' | sort
)

echo "brand assets rendered from $here"
