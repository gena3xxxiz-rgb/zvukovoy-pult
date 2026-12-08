#!/bin/sh
set -eu
cd "$(dirname "$0")"
target_dir="${CARGO_TARGET_DIR:-target}"
cargo build --locked --release --target-dir "$target_dir"
app_name=$(plutil -extract CFBundleName raw Info.plist)
minimum_macos=$(plutil -extract LSMinimumSystemVersion raw Info.plist)
bundle="dist/$app_name.app"
mkdir -p dist
staging=$(mktemp -d 'dist/.package.XXXXXX')
cleanup() {
    if [ -e "$staging/previous.app" ] && [ ! -e "$bundle" ]; then
        mv "$staging/previous.app" "$bundle" || return
    fi
    rm -rf "$staging"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
staged="$staging/$app_name.app"
resources="$staged/Contents/Resources"
mkdir -p "$staged/Contents/MacOS" "$resources"
cp Info.plist "$staged/Contents/Info.plist"
cp "$target_dir/release/audio-priority" "$staged/Contents/MacOS/audio-priority"
xcrun actool "$PWD/Icon/AppIcon.icon" --compile "$PWD/$resources" --platform macosx \
    --minimum-deployment-target "$minimum_macos" --app-icon AppIcon \
    --output-partial-info-plist "$PWD/$staging/icon-info.plist" \
    --output-format human-readable-text --errors --warnings
test -s "$resources/Assets.car"
test -s "$resources/AppIcon.icns"
codesign --force --sign "${MACOS_SIGN_IDENTITY:--}" "$staged"
codesign --verify --strict "$staged"
if [ -e "$bundle" ]; then
    mv "$bundle" "$staging/previous.app"
fi
mv "$staged" "$bundle"
printf '%s/%s\n' "$PWD" "$bundle"
