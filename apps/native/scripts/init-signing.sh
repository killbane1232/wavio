#!/usr/bin/env bash
# Bootstrap once for a new application ID. Never regenerate a released identity.
set +x
set -euo pipefail
umask 077
cd "$(dirname "$0")/../../.."
public=apps/native/signing
private=rustio-signing
if [[ -e "$private" || -e "$public/release-public.der" || -e "$public/android-certificate.sha256" ]]; then
    echo "Signing identity already exists. Restore its private backup to continue." >&2
    exit 1
fi
git check-ignore -q "$private/rustio-production.env" || { echo "Private folder must be ignored by git" >&2; exit 1; }
mkdir -p "$public"
mkdir "$private"
stage=$(mktemp -d "$private/.create.XXXXXX")
trap 'rm -rf "$stage"' EXIT

export RUSTIO_ANDROID_KEYSTORE_PASSWORD
RUSTIO_ANDROID_KEYSTORE_PASSWORD=$(openssl rand -hex 32)
openssl req -new -x509 -newkey rsa:4096 -sha256 -days 14610 \
    -subj '/CN=Rustio Android Release/O=Rustio' \
    -passout env:RUSTIO_ANDROID_KEYSTORE_PASSWORD \
    -keyout "$stage/android-key.pem" -out "$stage/certificate.crt" 2>"$stage/keygen.log" || {
    echo 'OpenSSL could not create the Android identity.' >&2; exit 1;
}
openssl pkcs12 -export -name rustio -inkey "$stage/android-key.pem" -in "$stage/certificate.crt" \
    -passin env:RUSTIO_ANDROID_KEYSTORE_PASSWORD -passout env:RUSTIO_ANDROID_KEYSTORE_PASSWORD \
    -out "$private/rustio.p12"
openssl x509 -in "$stage/certificate.crt" -outform DER | openssl dgst -sha256 -r | awk '{print $1}' >"$public/android-certificate.sha256"
openssl genpkey -algorithm ED25519 -out "$private/release.key"
openssl pkey -in "$private/release.key" -pubout -outform DER -out "$public/release-public.der"
[[ $(wc -c <"$public/release-public.der") -eq 44 ]]
chmod 644 "$public/release-public.der" "$public/android-certificate.sha256"
{
    printf 'RUSTIO_ANDROID_KEYSTORE_BASE64='
    openssl base64 -A -in "$private/rustio.p12"
    printf '\nRUSTIO_ANDROID_KEYSTORE_PASSWORD=%s\n' "$RUSTIO_ANDROID_KEYSTORE_PASSWORD"
    printf 'RUSTIO_UPDATE_KEY_BASE64='
    openssl base64 -A -in "$private/release.key"
    printf '\n'
} >"$private/rustio-production.env"
echo 'Save a secure backup of rustio-signing. Import rustio-production.env as GitHub AndroidEnv secrets.'
