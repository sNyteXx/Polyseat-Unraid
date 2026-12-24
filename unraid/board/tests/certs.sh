#!/usr/bin/env bash
# What Unraid has, for the tests: a certificate for all addresses of one server from an authority browsers know (here only
# node does), the next one after it, and the one Unraid makes itself. And the names of these addresses, as a hosts file.
#
#     certs.sh DIR HASH
set -euo pipefail
hash=$2
key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
mkdir -p "$1"
cd "$1"
{
  openssl req -x509 "${key[@]}" -days 2 -subj '/CN=An authority for tests' -keyout ca.key -out ca.pem
  echo "subjectAltName=DNS:*.$hash.myunraid.net" > names
  for one in bundle renewed; do
    openssl req "${key[@]}" -subj "/CN=*.$hash.myunraid.net" -keyout "$one.key" -out "$one.csr"
    openssl x509 -req -in "$one.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 -extfile names -out "$one.crt"
    cat "$one.crt" ca.pem "$one.key" > "$one.pem"
  done
  openssl req -x509 "${key[@]}" -days 2 -subj /CN=Testturm -keyout own.key -out own.crt
  cat own.crt own.key > own.pem
} 2> log || { cat log >&2; exit 1; }
{
  echo '127.0.0.1 localhost'
  for net in 0 1; do for i in {1..6}; do echo "10.77.$net.$i 10-77-$net-$i.$hash.myunraid.net"; done; done
} > hosts
