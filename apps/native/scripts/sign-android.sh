#!/usr/bin/env bash
# Sign only the prepared APK. Never pass the signing identity to Gradle or Cargo.
set +x
set -euo pipefail
umask 077
: "${RUSTIO_ANDROID_KEYSTORE_BASE64:?Missing Android keystore}"
: "${RUSTIO_ANDROID_KEYSTORE_PASSWORD:?Missing Android password}"
: "${RUSTIO_VERSION:?Missing release version}"
: "${RUSTIO_VERSION_CODE:?Missing Android versionCode}"
[[ $# == 2 ]] || { echo "Usage: $0 unsigned.apk output.apk" >&2; exit 1; }
input=$1
output=$2
root=$(cd "$(dirname "$0")/.." && pwd)
tools="${ANDROID_HOME:?Missing Android SDK}/build-tools/36.0.0"
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/rustio-android.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

printf '%s' "$RUSTIO_ANDROID_KEYSTORE_BASE64" | openssl base64 -d -A -out "$work/key.p12"
unset RUSTIO_ANDROID_KEYSTORE_BASE64
"$tools/zipalign" -P 16 -f 4 "$input" "$work/aligned.apk"
"$tools/apksigner" sign --ks "$work/key.p12" --ks-type PKCS12 --ks-key-alias rustio \
    --ks-pass env:RUSTIO_ANDROID_KEYSTORE_PASSWORD --key-pass env:RUSTIO_ANDROID_KEYSTORE_PASSWORD \
    --out "$work/signed.apk" "$work/aligned.apk"
unset RUSTIO_ANDROID_KEYSTORE_PASSWORD
"$tools/zipalign" -P 16 -c 4 "$work/signed.apk"
"$tools/apksigner" verify --verbose --print-certs "$work/signed.apk" >"$work/signers"
actual=$(awk '/^Signer #[0-9]+ certificate SHA-256 digest:/ {print tolower($NF)}' "$work/signers")
[[ $actual =~ ^[0-9a-f]{64}$ && $actual == "$(cat "$root/signing/android-certificate.sha256")" ]] || {
    echo 'Unexpected Rustio signing certificate' >&2
    exit 1
}
"$tools/aapt" dump badging "$work/signed.apk" >"$work/badging"
grep -Fq "package: name='io.github.killbane1232.rustio' versionCode='$RUSTIO_VERSION_CODE' versionName='$RUSTIO_VERSION'" "$work/badging"
for abi in arm64-v8a x86_64; do
    unzip -p "$work/signed.apk" "lib/$abi/librustio.so" > /dev/null
done
mkdir -p "$(dirname "$output")"
mv "$work/signed.apk" "$output"
echo "Verified Rustio $RUSTIO_VERSION, versionCode $RUSTIO_VERSION_CODE, certificate SHA-256 $actual"
