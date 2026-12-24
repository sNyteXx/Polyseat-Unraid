#!/usr/bin/env bash
# Tests what does not need Android: links, orders, answers, pauses, and the whole talk with a board that is made up. All
# it needs is a JDK. The rest is in device-test.sh.
#
#     test.sh [part of a test's name]
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# These know nothing of Android, and the compiler sees to it that it stays like that.
pure=()
for name in Board Condition Invitation Journal Json Loop Order Problem Store; do
    pure+=("$here/src/polyseat/helper/$name.java")
done
keytool -genkeypair -alias board -keyalg EC -groupname secp256r1 -dname CN=board -ext SAN=dns:localhost \
    -storetype PKCS12 -keystore "$work/board.p12" -storepass changeit 2>/dev/null &
javac -encoding UTF-8 -d "$work" "${pure[@]}" "$here"/test/pure/*.java
wait $!
# The certificate that the board shows is the only one that is trusted.
java -cp "$work" -Dfolder="$work" \
    -Djavax.net.ssl.keyStore="$work/board.p12" -Djavax.net.ssl.keyStorePassword=changeit \
    -Djavax.net.ssl.trustStore="$work/board.p12" -Djavax.net.ssl.trustStorePassword=changeit \
    polyseat.helper.Tests "${1:-}"
