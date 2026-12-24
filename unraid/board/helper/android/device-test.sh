#!/usr/bin/env bash
# Tests the whole app on an emulator that is running, with a board and a Moonlight that are made up. Takes some minutes,
# because it restarts the device once and waits two minutes for somebody who does not come.
#
#     [ANDROID_SERIAL=emulator-5554] [WORK=folder] device-test.sh [part of a test's name]
#     WORK=folder device-test.sh build
#
# With the second one first, the tests can run where there is an emulator but no JDK. Certificates are only trusted if
# everybody trusts them, so what this builds is an app that also trusts an authority made up here.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}
export PATH=$sdk/platform-tools:$PATH ANDROID_SERIAL=${ANDROID_SERIAL:-emulator-5554}
work=${WORK:-$(mktemp -d)}
[[ -n ${WORK:-} ]] || trap 'rm -rf "$work"' EXIT

certificates() {
    openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=only for tests" \
        -keyout "$work/ca.key" -out "$work/ca.pem"
    openssl req -newkey rsa:2048 -nodes -subj "/CN=board" -keyout "$work/board.key" -out "$work/board.csr"
    openssl x509 -req -in "$work/board.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial -days 30 \
        -extfile <(echo "subjectAltName=IP:10.0.2.2") -out "$work/board.pem"
}

build() {
    mkdir -p "$work"
    certificates 2>"$work/openssl.log" || { cat "$work/openssl.log" >&2; exit 1; }
    TEST_CA=$work/ca.pem "$here/build.sh" "$work/helper.apk"
    "$here/build.sh" "$work/moonlight.apk" "$here/test/moonlight"
    rm -rf "$work/artemis"
    cp -R "$here/test/moonlight" "$work/artemis"
    sed -i 's/package="com.limelight"/package="com.limelight.noir"/; s/12\.1/20.2.6/' \
        "$work/artemis/AndroidManifest.xml"
    "$here/build.sh" "$work/artemis.apk" "$work/artemis"
}

if [[ ${1:-} == build ]]; then
    build
    exit
fi
[[ -e $work/artemis.apk ]] || build
python3 "$here/test/device.py" "$work" "${1:-}"
