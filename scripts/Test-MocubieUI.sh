#!/bin/bash
# GPUI's debug driver sends events to the isolated test host over stdin.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
    echo "Usage: $0 [--case NAME] [--theme Light|Dark|Both] [--width PX] [--height PX] [--offline] [--verbose]"
}
name=All
theme=Light
width=930
height=680
verbose=0
build=target/gui-tests/build
options=(--locked --bins --manifest-path tests/gui/Cargo.toml --target-dir "$build")
while (( $# )); do
    case "$1" in
        --case) name=${2:?expected a case name}; shift ;;
        --theme) theme=${2:?expected a theme}; shift ;;
        --width) width=${2:?expected a width}; shift ;;
        --height) height=${2:?expected a height}; shift ;;
        --offline) options+=(--offline) ;;
        --verbose) verbose=1 ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done
cargo build "${options[@]}"
exec "$build/debug/suite" "$name" "$theme" "$width" "$height" "$verbose"
