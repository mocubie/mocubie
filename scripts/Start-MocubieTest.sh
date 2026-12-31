#!/bin/bash
# Run a persistent, offline test profile outside the regular application library.
set -euo pipefail
cd "$(dirname "$0")/.."
profile=default
prepare=false
while (( $# )); do
    case "$1" in
        --profile) profile=${2:?expected a profile name}; shift ;;
        --prepare-only) prepare=true ;;
        *) echo "Usage: $0 [--profile NAME] [--prepare-only]" >&2; exit 2 ;;
    esac
    shift
done
[[ $profile =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$ ]] || { echo 'Invalid profile name.' >&2; exit 2; }
root="$PWD/target/mocubie-test"
source="$PWD/target/debug/mocubie"
binary="$root/MocubieTest"
export MOCUBIE_HOME="$root/libraries/$profile"
export UV_OFFLINE=1 UV_PYTHON_DOWNLOADS=never npm_config_offline=true
for path in target target/debug "$source" "$root" "$root/libraries" "$MOCUBIE_HOME" "$binary"; do
    [[ ! -L "$path" ]] || { echo "Refusing linked test path $path" >&2; exit 1; }
done
[[ -x "$source" ]] || { echo 'Run cargo build --locked first.' >&2; exit 1; }
[[ ! -d "$binary" ]] || { echo "Expected a file at $binary" >&2; exit 1; }
[[ ! -e "$MOCUBIE_HOME/storage.json" && ! -L "$MOCUBIE_HOME/storage.json" ]] || {
    echo 'This profile has storage overrides. Choose a fresh --profile.' >&2
    exit 1
}
if pgrep -x MocubieTest >/dev/null; then
    echo 'Quit the previous MocubieTest process first.' >&2
    exit 1
elif [[ $? != 1 ]]; then
    echo 'Cannot check for an existing MocubieTest process.' >&2
    exit 1
fi
mkdir -p "$MOCUBIE_HOME"
stage=$(mktemp "$root/.stage.XXXXXXXX")
trap 'rm -f "$stage"' EXIT
cp "$source" "$stage"
chmod 755 "$stage"
if [[ $("$stage" info --json | plutil -extract desktop raw -) != true ]]; then
    echo 'Build with the default desktop feature first.' >&2
    exit 1
fi
mv -f "$stage" "$binary"
printf 'Executable=%s\nMOCUBIE_HOME=%s\n' "$binary" "$MOCUBIE_HOME"
if ! $prepare; then
    cd "$root"
    exec "$binary"
fi
