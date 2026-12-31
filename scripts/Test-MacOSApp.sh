#!/bin/bash
# Test the archived app after relocation, including paths with spaces and Unicode.
set -euo pipefail
cd "$(dirname "$0")/.."
profile=release
format=zip
for option in "$@"; do
    case "$option" in
        --debug) profile=debug ;;
        --dmg) format=dmg ;;
        *) echo "Usage: $0 [--debug] [--dmg]" >&2; exit 2 ;;
    esac
done
out="$PWD/target/installer/$profile"
version=$(plutil -extract CFBundleShortVersionString raw "$out/Mocubie.app/Contents/Info.plist")
work=$(mktemp -d "$out/.test.XXXXXXXX")
mountpoint="$work/volume"
mounted=false
cleanup() {
    if $mounted; then
        hdiutil detach -quiet "$mountpoint" || exit 1
    fi
    rm -rf "$work"
}
trap cleanup EXIT
cd "$work"
export MOCUBIE_HOME="$work/Test Library" UV_OFFLINE=1 UV_PYTHON_DOWNLOADS=never npm_config_offline=true
archive="$out/Mocubie-$version-macos-$(uname -m).$format"
app="$work/测试 App/Mocubie.app"
if [[ $format == dmg ]]; then
    hdiutil verify -quiet -nocache "$archive"
    mkdir "$mountpoint"
    hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mountpoint" "$archive"
    mounted=true
    test "$(readlink "$mountpoint/Applications")" = /Applications
    ditto "$mountpoint/Mocubie.app" "$app"
    hdiutil detach -quiet "$mountpoint"
    mounted=false
else
    ditto -x -k "$archive" "测试 App"
fi
codesign --verify --strict "$app"
contents="$app/Contents"
test "$(plutil -extract CFBundleExecutable raw "$contents/Info.plist")" = mocubie
test "$(plutil -extract CFBundleVersion raw "$contents/Info.plist")" = "$version"
test "$(plutil -extract CFBundleShortVersionString raw "$contents/Info.plist")" = "$version"
cli="$contents/MacOS/mocubie"
test "$(xcrun lipo -archs "$cli")" = "$(uname -m)"
icon=$(plutil -extract CFBundleIconName raw "$contents/Info.plist")
fallback=$(plutil -extract CFBundleIconFile raw "$contents/Info.plist")
test "$icon" = Mocubie
test "${fallback%.icns}" = "$icon"
iconutil -c iconset "$contents/Resources/$icon.icns" -o "$work/$icon.iconset"
test -s "$work/$icon.iconset/icon_16x16.png"
test -s "$work/$icon.iconset/icon_512x512@2x.png"
# A flat icon can look correct in Finder but lose glass and appearance variants.
xcrun assetutil --info "$contents/Resources/Assets.car" | /usr/bin/jq -e --arg icon "$icon" '
    [.[] | select(.AssetType == "IconImageStack" and .Name == $icon and .LayerCount >= 2)
         | .Appearance] |
    contains(["NSAppearanceNameAqua", "NSAppearanceNameDarkAqua", "ISAppearanceTintable"])
' >/dev/null || { echo 'Missing layered macOS icon appearances.' >&2; exit 1; }
# Exercise the same link as the macOS menu without touching /usr/local/bin.
mkdir "$work/bin"
ln -s "$cli" "$work/bin/mocubie"
(
    export PATH="$work/bin:/usr/bin:/bin"
    test "$(command -v mocubie)" = "$work/bin/mocubie"
    test "$(mocubie --version)" = "mocubie $version"
    test "$(mocubie info --json | plutil -extract desktop raw -)" = true
)
# A Finder launch has no shell profile. Runtimes are optional for authoring.
env -u NVM_DIR PATH=/usr/bin:/bin:/usr/sbin:/sbin "$cli" doctor --json > doctor.json
test "$(plutil -extract platform raw doctor.json)" = macos
"$cli" init "Echo app" --id org.example.echo --runtime python --json
"$cli" validate "Echo app" --strict --json
"$cli" pack "Echo app" --json
unzip -tq org.example.echo-0.1.0.zip
echo "Passed Mocubie $version ($profile, $format)"
