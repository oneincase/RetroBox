#!/usr/bin/env bash
# Run on a fresh signing runner. Do not build third-party code here.
set -euo pipefail
umask 077
: "${RETROBOX_ANDROID_KEYSTORE_PATH:?}" "${RETROBOX_ANDROID_KEYSTORE_PASSWORD:?}" "${RETROBOX_ANDROID_KEY_ALIAS:?}" "${RETROBOX_ANDROID_CERT_SHA256:?}"
export RETROBOX_ANDROID_KEY_PASSWORD="${RETROBOX_ANDROID_KEY_PASSWORD:-$RETROBOX_ANDROID_KEYSTORE_PASSWORD}"
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
key=(-keystore "$RETROBOX_ANDROID_KEYSTORE_PATH" -storepass:env RETROBOX_ANDROID_KEYSTORE_PASSWORD)
keytool -exportcert "${key[@]}" -alias "$RETROBOX_ANDROID_KEY_ALIAS" -file "$tmp/signer.cer"
digest=$(shasum -a 256 "$tmp/signer.cer" | cut -d' ' -f1)
[[ "$digest" == "$RETROBOX_ANDROID_CERT_SHA256" ]] || { echo "Unexpected Android certificate" >&2; exit 1; }
# Exercise the private key without signing a distributable application.
keytool -certreq "${key[@]}" -keypass:env RETROBOX_ANDROID_KEY_PASSWORD -alias "$RETROBOX_ANDROID_KEY_ALIAS" -file "$tmp/probe.csr"
echo "Android signing certificate SHA-256 $digest"
if [[ ${1:-} == --check-key ]]; then exit 0; fi

src=${1:?unsigned package directory}
out=${2:?signed package directory}
bt="${ANDROID_HOME:?}/build-tools/36.0.0"
"$bt/apksigner" sign --ks "$RETROBOX_ANDROID_KEYSTORE_PATH" --ks-key-alias "$RETROBOX_ANDROID_KEY_ALIAS" \
    --ks-pass env:RETROBOX_ANDROID_KEYSTORE_PASSWORD --key-pass env:RETROBOX_ANDROID_KEY_PASSWORD \
    --out "$tmp/app-release.apk" "$src/app-release-unsigned.apk"
"$bt/zipalign" -c -P 16 4 "$tmp/app-release.apk"
certs=$("$bt/apksigner" verify --print-certs "$tmp/app-release.apk")
grep -Fx "Signer #1 certificate SHA-256 digest: $digest" <<< "$certs"
info=$("$bt/aapt2" dump badging "$tmp/app-release.apk")
[[ "$info" == "package: name='com.retrobox' "* && "$info" != *application-debuggable* ]]
[[ "$info" == *"versionName='${VERSION_NAME:?}'"* && "$info" == *"versionCode='${VERSION_CODE:?}'"* ]]
jarsigner "${key[@]}" -keypass:env RETROBOX_ANDROID_KEY_PASSWORD -signedjar "$tmp/app-release.aab" \
    "$src/app-release.aab" "$RETROBOX_ANDROID_KEY_ALIAS"
jarsigner -J-Duser.language=en -verify "$tmp/app-release.aab" > "$tmp/verification"
grep -F 'jar verified.' "$tmp/verification"
mkdir -p "$out"
cp "$tmp/app-release.apk" "$tmp/app-release.aab" "$src/mapping.txt" "$src/native-debug-symbols.zip" "$out/"
