#!/bin/bash
# Package an existing Apple Silicon binary. Signing and notarization are all-or-nothing.
set +x
set -euo pipefail
export LC_ALL=C TZ=UTC

fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $# == 3 ]] || fail "Usage: $0 X.Y.Z /path/to/rustio /path/to/output"
version=$1
binary=$2
[[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || fail "Expected X.Y.Z"
[[ -f $binary && -x $binary ]] || fail "Missing executable: $binary"

certificate=${APPLE_CERTIFICATE_BASE64:-}
certificate_password=${APPLE_CERTIFICATE_PASSWORD:-}
team=${APPLE_TEAM_ID:-}
apple_id=${APPLE_ID:-}
app_password=${APPLE_APP_PASSWORD:-}
unset APPLE_CERTIFICATE_BASE64 APPLE_CERTIFICATE_PASSWORD APPLE_TEAM_ID APPLE_ID APPLE_APP_PASSWORD
if [[ -n $certificate$certificate_password$team$apple_id$app_password ]]; then
    [[ -n $certificate && -n $certificate_password && -n $team && -n $apple_id && -n $app_password ]] ||
        fail "Set all five Apple signing and notarization secrets, or leave all five empty."
    [[ $team =~ ^[A-Z0-9]{10}$ ]] || fail "Invalid Apple Team ID"
fi

root=$(cd "$(dirname "$0")/../../.." && pwd -P)
icon="$root/apps/mobile/assets/images/icon.png"
archive="Rustio-$version-macos-arm64.zip"
mkdir -p "$3"
output=$(cd "$3" && pwd -P)
for name in Rustio.app "$archive"; do
    [[ ! -e "$output/$name" && ! -L "$output/$name" ]] || fail "Output already exists: $output/$name"
done
/usr/bin/lipo "$binary" -verify_arch arm64
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/rustio-macos.XXXXXXXX")
keychain=
cleanup() {
    if [[ -n $keychain ]]; then
        /usr/bin/security delete-keychain "$keychain" || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

umask 022
app="$work/Rustio.app"
resources="$app/Contents/Resources"
icons="$work/Rustio.iconset"
mkdir -p "$resources" "$icons" "$app/Contents/MacOS"
install -m 755 "$binary" "$app/Contents/MacOS/Rustio"
install -m 644 "$root/LICENSE.txt" "$root/apps/native/assets/"{Inter,Lucide}-LICENSE "$resources/"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        pixels=$((size * scale))
        suffix=
        if [[ $scale == 2 ]]; then suffix=@2x; fi
        sips -z "$pixels" "$pixels" "$icon" --out "$icons/icon_${size}x$size$suffix.png" >/dev/null
    done
done
iconutil -c icns "$icons" -o "$resources/Rustio.icns"
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Rustio</string>
    <key>CFBundleDisplayName</key><string>Rustio</string>
    <key>CFBundleIdentifier</key><string>io.github.killbane1232.rustio</string>
    <key>CFBundleExecutable</key><string>Rustio</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleIconFile</key><string>Rustio.icns</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>Rustio connects to your selected music server on the local network.</string>
    <key>NSHumanReadableCopyright</key><string>See the licenses bundled with Rustio.</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

if [[ -n $certificate ]]; then
    # Keep private material in a per-run directory outside the artifacts. Do
    # not replace the default keychain or enumerate the user's identities.
    umask 077
    keychain="$work/signing.keychain-db"
    password=$(/usr/bin/openssl rand -hex 32)
    printf '%s' "$certificate" | /usr/bin/base64 -D >"$work/developer.p12"
    unset certificate
    security create-keychain -p "$password" "$keychain"
    security set-keychain-settings -lut 7200 "$keychain"
    security unlock-keychain -p "$password" "$keychain"
    security import "$work/developer.p12" -k "$keychain" -P "$certificate_password" -T /usr/bin/codesign
    unset certificate_password
    rm -f "$work/developer.p12"
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
    unset password
    identity=$(security find-identity -v -p codesigning "$keychain" |
        awk -v team="$team" '/"Developer ID Application: / && index($0, "(" team ")\"") { print $2 }')
    [[ $identity =~ ^[A-Fa-f0-9]{40}$ ]] || fail "Expected one Developer ID Application identity for this team."
    umask 022
    codesign --force --keychain "$keychain" --sign "$identity" --timestamp --options runtime "$app"
    codesign --verify --strict "$app"
    ditto -c -k --sequesterRsrc --keepParent "$app" "$work/submit.zip"
    xcrun notarytool submit "$work/submit.zip" --wait --timeout 30m --output-format json \
        --apple-id "$apple_id" --team-id "$team" --password "$app_password" >"$work/notary.json"
    unset app_password apple_id
    [[ $(plutil -extract status raw "$work/notary.json") == Accepted ]] ||
        fail "Apple did not accept the notarization submission."
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    ditto -c -k --sequesterRsrc --keepParent "$app" "$work/$archive"
else
    echo "Using ad hoc signing. This build has no Apple notarization." >&2
    codesign --force --sign - --timestamp=none "$app"
    # Remove packaging-time variation for the same binary and source revision.
    epoch=${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct 2>/dev/null || true)}
    timestamp=$(date -u -r "${epoch:-946684800}" '+%Y%m%d%H%M.%S')
    find "$app" -exec touch -t "$timestamp" {} +
    ditto -c -k --norsrc --keepParent "$app" "$work/$archive"
fi

# Test the exact artifact that will be published, including its resource seal.
ditto -x -k "$work/$archive" "$work/check"
codesign --verify --strict --verbose=2 "$work/check/Rustio.app"
mv "$app" "$output/Rustio.app"
mv "$work/$archive" "$output/$archive"
printf 'Packaged %s\n' "$output/$archive"
