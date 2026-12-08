#!/bin/sh
# Creates a throwaway certificate authority and two certificates for the demo:
#
#   certs/ca.pem                       the CA; clients and the gateway trust it
#   certs/edge.pem, edge.key           the gateway's listener
#   certs/partner.pem, partner.key   the partner provider (an https upstream)
#
# Everything is valid for `localhost` and 127.0.0.1 only. Never reuse these
# keys: they are generated for a demonstration and are not protected.
set -eu

cd "$(dirname "$0")"
mkdir -p certs
cd certs

# Git Bash on Windows rewrites arguments that look like paths; a subject such
# as "/CN=..." is one of them.
export MSYS_NO_PATHCONV=1

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -keyout ca.key -out ca.pem -days 30 -subj "/CN=Delivery platform demo CA" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null

for name in edge partner; do
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
    -keyout "$name.key" -out "$name.csr" -subj "/CN=localhost" 2>/dev/null
  printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n' > "$name.ext"
  openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial \
    -out "$name.pem" -days 30 -extfile "$name.ext" 2>/dev/null
  rm -f "$name.csr" "$name.ext"
done
rm -f ca.srl

echo "certificates written to $(pwd)"
