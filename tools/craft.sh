#!/usr/bin/env bash
# Craft Anything driver for PeaceCraft3: a fast second opinion beside tools/rea.sh.
#
#   tools/craft.sh <tool> <path> [options]   # e.g. native-xrefs-list game.dll --address 0x6f875588
#   tools/craft.sh commands                  # list every tool
#
# Runs the pinned craft-anything-cli in Deep mode with text output. Evidence is
# kept in .rea/craft.cany. The CLI is downloaded and checksum-verified into
# .tools/craft-anything on first use. Linux x86_64 only.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="0.7.0"
TARBALL="craft-anything-$VERSION-linux-x86_64.tar.gz"
SHA256="841e9967166df83413f03642c367716fd3f0f0175d5b3dc8617d5e79502b9df5"
DIR="$ROOT/.tools/craft-anything"
CLI="$DIR/craft-anything-$VERSION-linux-x86_64/bin/craft-anything-cli"

if [ ! -x "$CLI" ]; then
  mkdir -p "$DIR/dl"
  gh release download "v$VERSION" -R storytold/craft-anything -p "$TARBALL" -D "$DIR/dl" --clobber
  echo "$SHA256  $DIR/dl/$TARBALL" | sha256sum -c --quiet
  tar xzf "$DIR/dl/$TARBALL" -C "$DIR"
fi

[ $# -ge 1 ] || { "$CLI" --help; exit 0; }
tool="$1"; shift
args=()
if [ $# -ge 1 ]; then
  # the CLI refuses relative target paths
  [ -f "$1" ] || { echo "no such file: $1" >&2; exit 1; }
  args=("$(realpath "$1")"); shift
fi
mkdir -p "$ROOT/.rea"
exec "$CLI" --deep --project "$ROOT/.rea/craft.cany" "$tool" "${args[@]}" --output-format text "$@"
