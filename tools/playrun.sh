#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
exec cargo run --quiet --locked --offline -p pcx-play --bin playrun -- "$@"
