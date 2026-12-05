#!/bin/sh
# Build NoSignal.saver, the macOS screen saver bundle.
#
#   scripts/build-mac-saver.sh            # arm64 or x86_64, whatever this Mac is
#   scripts/build-mac-saver.sh universal  # both, needs: rustup target add x86_64-apple-darwin aarch64-apple-darwin
#   scripts/build-mac-saver.sh install    # build, then copy to ~/Library/Screen Savers
#
# The result is dist/NoSignal.saver.  It is ad-hoc signed; for distribution
# outside your own machines sign it with a Developer ID and notarize it.
set -eu
cd "$(dirname "$0")/.."

PROFILE=dist
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
OUT=dist/NoSignal.saver
LIB=libnosignal_saver.dylib

mode=${1:-native}
case "$mode" in
  universal)
    cargo build --profile "$PROFILE" -p nosignal-saver --target aarch64-apple-darwin
    cargo build --profile "$PROFILE" -p nosignal-saver --target x86_64-apple-darwin
    mkdir -p "target/$PROFILE"
    lipo -create -output "target/$PROFILE/$LIB" \
      "target/aarch64-apple-darwin/$PROFILE/$LIB" \
      "target/x86_64-apple-darwin/$PROFILE/$LIB"
    ;;
  native|install)
    cargo build --profile "$PROFILE" -p nosignal-saver
    ;;
  *)
    echo "usage: $0 [native|universal|install]" >&2
    exit 2
    ;;
esac

rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
sed "s/@VERSION@/$VERSION/g" crates/nosignal-saver/Info.plist > "$OUT/Contents/Info.plist"
cp "target/$PROFILE/$LIB" "$OUT/Contents/MacOS/NoSignal"
install_name_tool -id "@executable_path/../MacOS/NoSignal" "$OUT/Contents/MacOS/NoSignal" 2>/dev/null || true
printf 'BNDL????' > "$OUT/Contents/PkgInfo"
# The picture System Settings shows in its screen saver chooser (without
# it, a generic spiral): thumbnail.png 90x58 and thumbnail@2x.png 180x116,
# RGB without alpha, plus the same pair joined into a HiDPI thumbnail.tiff
# as Aerial ships it (the chooser, WallpaperLegacyExtension, loads it with
# NSBundle imageForResource:"thumbnail" once and caches the tile for good;
# see the install step).  The picture is the plain EBU colour bars, no TV
# effects: assets/testcards/ebu-colour-bars.png cropped to its middle
# 768x495 (45:29, every bar whole) and scaled with sips.
cp assets/saver/thumbnail.png "assets/saver/thumbnail@2x.png" "$OUT/Contents/Resources/"
# The licences travel with the bundle (the analogtv notice asks for that).
cp LICENSE NOTICE "$OUT/Contents/Resources/"
tiffutil -cathidpicheck assets/saver/thumbnail.png "assets/saver/thumbnail@2x.png" \
  -out "$OUT/Contents/Resources/thumbnail.tiff" 2>/dev/null
codesign --force --sign - --timestamp=none "$OUT"
echo "built $OUT ($(lipo -archs "$OUT/Contents/MacOS/NoSignal"))"

if [ "$mode" = install ]; then
  DEST="$HOME/Library/Screen Savers"
  mkdir -p "$DEST"
  rm -rf "$DEST/NoSignal.saver"
  cp -R "$OUT" "$DEST/"
  echo "installed to $DEST/NoSignal.saver"
  # The chooser caches each saver's tile once, as
  # sha256("<bundle path>-NoSignal").png, and never reads the bundle again,
  # so a new picture would not show.  Drop our tile so the next look at the
  # list makes a new one.  The extension is left running: stopping it under
  # an open System Settings left an empty dark tile (Drivey, 2026-12-04).
  cache="$(getconf DARWIN_USER_CACHE_DIR)com.apple.wallpaper.extension.legacy/com.apple.wallpaper.legacy.thumbnails"
  key="$(printf '%s' "$DEST/NoSignal.saver-NoSignal" | shasum -a 256 | cut -d' ' -f1)"
  if [ -n "$key" ] && [ -f "$cache/$key.png" ]; then
    rm -f -- "$cache/$key.png"
    echo "cleared the chooser's cached tile; quit and reopen System Settings to see the new one"
  fi
  echo "Open System Settings > Screen Saver and pick NoSignal."
  echo "If it was already selected, the legacyScreenSaver process may need a nudge:"
  echo "  killall legacyScreenSaver 2>/dev/null; killall \"System Settings\" 2>/dev/null"
fi
