#!/bin/sh
# Record a demo video of a real run: switch-on, static, the dial with its
# transitions and effects.  macOS only (uses AVFoundation to encode).
#
#   scripts/make-demo.sh [out.mp4] [seconds] [extra nosignal flags...]
#
# Defaults: demo.mp4, 300 s, 1920x1080 at 30 fps, hostname shown as
# "NOSIGNAL" so nothing private appears.
set -eu
cd "$(dirname "$0")/.."
OUT=${1:-demo.mp4}
SECONDS_=${2:-300}
shift $(( $# >= 2 ? 2 : $# ))
cargo build --release -p nosignal
swiftc -O scripts/bgra2mp4.swift -o target/release/bgra2mp4
./target/release/nosignal --record - --size 1920x1080 --fps 30 --seconds "$SECONDS_" --ident NOSIGNAL "$@" \
  | ./target/release/bgra2mp4 1920 1080 30 "$OUT"
