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
# RGB without alpha, rendered from the PTV card through the set, plus the
# same pair joined into a HiDPI thumbnail.tiff as Aerial ships it (the
# chooser loads it with NSBundle imageForResource:"thumbnail"; Info.plist
# also names it, ScreenSaverThumbnail).  Same recipe as Drivey's.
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
  echo "Open System Settings > Screen Saver and pick NoSignal."
  echo "If it was already selected, the legacyScreenSaver process may need a nudge:"
  echo "  killall legacyScreenSaver 2>/dev/null; killall \"System Settings\" 2>/dev/null"
fi
