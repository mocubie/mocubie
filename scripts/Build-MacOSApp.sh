#!/bin/bash
# Assemble the native app, ZIP and optional drag-to-install disk image.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -s) == Darwin ]] || { echo 'Run this script on macOS.' >&2; exit 1; }

profile=release
dmg=false
tag=
options=(--locked --bin mocubie --target-dir target)
while (( $# )); do
    case "$1" in
        --debug) profile=debug ;;
        --offline) options+=(--offline) ;;
        --dmg) dmg=true ;;
        --tag) tag=${2:?expected a release tag}; shift ;;
        *) echo "Usage: $0 [--debug] [--offline] [--dmg] [--tag vX.Y.Z]" >&2; exit 2 ;;
    esac
    shift
done
if [[ $profile == release ]]; then options+=(--release); fi
cargo build "${options[@]}"

out="$PWD/target/installer/$profile"
mkdir -p "$out"
work=$(mktemp -d "$out/.bundle.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export MOCUBIE_HOME="$work/home"
app="$work/image/Mocubie.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "target/$profile/mocubie" "$contents/MacOS/mocubie"
version=$("$contents/MacOS/mocubie" info --json | plutil -extract version raw -)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid bundle version $version" >&2; exit 1; }
if [[ -n $tag && $tag != "v$version" ]]; then
    echo "Tag '$tag' does not match the app version. Expected v$version." >&2
    exit 1
fi
sed "s/@VERSION@/$version/g" installer/macos/Info.plist > "$contents/Info.plist"
# Compile the editable Icon Composer document and its legacy ICNS together.
# Match the linked executable, even with a custom MACOSX_DEPLOYMENT_TARGET.
minimum=$(xcrun vtool -show-build "$contents/MacOS/mocubie" | awk '$1 == "minos" || $1 == "version" {print $2; exit}')
[[ -n $minimum ]] || { echo 'Cannot determine macOS deployment target.' >&2; exit 1; }
xcrun --sdk macosx actool installer/macos/Mocubie.icon \
    --compile "$contents/Resources" --platform macosx --target-device mac \
    --minimum-deployment-target "$minimum" --app-icon Mocubie \
    --standalone-icon-behavior all --output-partial-info-plist "$work/icon.plist" \
    --output-format human-readable-text --warnings --errors
(cd "$work" && /usr/libexec/PlistBuddy -c 'Merge icon.plist' "$contents/Info.plist")
plutil -lint "$contents/Info.plist"
test -s "$contents/Resources/Assets.car"
test -s "$contents/Resources/Mocubie.icns"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"

name="Mocubie-$version-macos-$(uname -m)"
ditto -c -k --keepParent --norsrc "$app" "$work/$name.zip"
if $dmg; then
    ln -s /Applications "$work/image/Applications"
    hdiutil create -quiet -volname Mocubie -srcfolder "$work/image" \
        -fs HFS+ -format UDZO "$work/$name.dmg"
fi
# Stage a complete bundle before replacing an earlier build.
if [[ -e "$out/Mocubie.app" ]]; then mv "$out/Mocubie.app" "$work/previous.app"; fi
mv "$app" "$out/Mocubie.app"
mv "$work/$name.zip" "$out/$name.zip"
printf '%s\n' "$out/Mocubie.app" "$out/$name.zip"
if $dmg; then
    mv "$work/$name.dmg" "$out/$name.dmg"
    printf '%s\n' "$out/$name.dmg"
fi
