#!/usr/bin/env bash
# Builds the app with the tools that come with the Android SDK, and nothing else.
#
#     [APK_KEY=key.p12 APK_KEY_PASS=file] build.sh OUT.apk [FOLDER]
#
# APK_KEY is the PKCS12 file with the key to sign with, APK_KEY_PASS a file with its password. Android accepts an update
# only if it has the key of the version before, so there is one key for all versions, and it is not in this repository.
# Without the two a key is made up next to OUT.apk, which is good enough for tests.
#
# The same sources, key, SDK and JDK (17 or later) give the same file, byte by byte. That takes an RSA key: signatures
# with others differ from one time to the next. FOLDER is only for the tests, which have another small app to build.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
die() { echo "build.sh: $*" >&2; exit 1; }

[[ $# -eq 1 || $# -eq 2 ]] || die "usage: build.sh OUT.apk [FOLDER]"
mkdir -p "$(dirname "$1")"
out=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
app=$(cd "${2:-$here}" && pwd)
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}

# The newest one that is a release and complete.
newest() { # folder, file it has to have
    local dir best=
    while read -r dir; do
        if [[ -e $dir/$2 ]]; then best=$dir; fi
    done < <(find "$sdk/$1" -mindepth 1 -maxdepth 1 -regex '.*/\(android-\)?[0-9.]+' 2>/dev/null | sort -V)
    [[ -n $best ]] || die "there are no $1 in $sdk"
    echo "$best"
}
tools=$(newest build-tools d8)
platform=$(newest platforms android.jar)
min=$(sed -n 's/.*minSdkVersion="\([0-9]*\)".*/\1/p' "$app/AndroidManifest.xml")
version=$(sed -n 's/.*versionCode="\([0-9]*\)".*/\1/p' "$app/AndroidManifest.xml")

if [[ -n ${APK_KEY:-} ]]; then
    [[ -r $APK_KEY && -r ${APK_KEY_PASS:-} ]] || die "APK_KEY and APK_KEY_PASS have to be files that can be read"
    key=$APK_KEY pass=$APK_KEY_PASS
    keytool -list -storetype PKCS12 -keystore "$key" -storepass:file "$pass" >/dev/null 2>&1 \
        || die "APK_KEY is no PKCS12 file, or APK_KEY_PASS is not its password"
else
    key=$out.test-key.p12 pass=$out.test-key.pass
    if [[ ! -e $key ]]; then
        echo testtest >"$pass"
        keytool -genkeypair -alias test -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=only for tests" \
            -storetype PKCS12 -keystore "$key" -storepass:file "$pass" 2>/dev/null
    fi
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/classes" "$work/dex" "$work/java"
cp "$app/AndroidManifest.xml" "$work/"
resources=()
if [[ -d $app/res ]]; then resources=("$app/res"); fi
if [[ -n ${TEST_CA:-} ]]; then
    # Only device-test.sh wants this: a certificate authority of its own, which no device in use should ever trust.
    [[ -z ${APK_KEY:-} ]] || die "TEST_CA does not go with a real key"
    mkdir -p "$work/test/raw" "$work/test/xml"
    cp "$TEST_CA" "$work/test/raw/test_ca.pem"
    cat >"$work/test/xml/test_network.xml" <<'XML'
<network-security-config>
    <base-config><trust-anchors><certificates src="@raw/test_ca" /></trust-anchors></base-config>
</network-security-config>
XML
    sed -i 's/<application/& android:networkSecurityConfig="@xml\/test_network"/' "$work/AndroidManifest.xml"
    resources+=("$work/test")
fi
compiled=()
for folder in "${resources[@]}"; do
    compiled+=("$work/${#compiled[@]}.zip")
    "$tools/aapt2" compile --dir "$folder" -o "${compiled[-1]}"
done
"$tools/aapt2" link -I "$platform/android.jar" --manifest "$work/AndroidManifest.xml" --version-name "$version" \
    --no-compile-sdk-metadata --java "$work/java" -o "$work/bare.apk" "${compiled[@]}"

# Java 8 is what both the compiler and Android understand without a word about the other's libraries. The stubs are what
# android.jar leaves out for lambdas. The d8 of build-tools 34 breaks down if parameters have no names.
find "$app/src" "$work/java" -name '*.java' | sort >"$work/sources"
javac -nowarn -Xlint:-options -encoding UTF-8 -source 8 -target 8 -g:source,lines -parameters \
    -bootclasspath "$tools/core-lambda-stubs.jar:$platform/android.jar" -d "$work/classes" "@$work/sources"
find "$work/classes" -name '*.class' | sort >"$work/list"
"$tools/d8" --release --min-api "$min" --lib "$platform/android.jar" --output "$work/dex" "@$work/list"

# A zip remembers when its files were made. These are all from the same moment.
find "$work/dex" -type f -exec touch -d '2020-01-01T00:00:00Z' {} +
jar --update --file "$work/bare.apk" --no-manifest --date 2020-01-01T00:00:00Z -C "$work/dex" classes.dex
"$tools/zipalign" -f -p 4 "$work/bare.apk" "$work/aligned.apk"
"$tools/apksigner" sign --ks "$key" --ks-type PKCS12 --ks-pass "file:$pass" --min-sdk-version "$min" \
    --v1-signing-enabled false --v4-signing-enabled false --out "$out" "$work/aligned.apk"
"$tools/apksigner" verify --min-sdk-version "$min" "$out"

echo "$out: version $version, $(stat -c %s "$out") bytes, made with build-tools ${tools##*/} and ${platform##*/}"
if [[ -z ${APK_KEY:-} ]]; then
    echo "ONLY FOR TESTS: signed with a key that was made up (${key##*/}). A real version cannot update this one."
fi
