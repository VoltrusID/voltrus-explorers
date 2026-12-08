#!/usr/bin/env bash
# Start or stop the RabbitMQ 4 broker the CFX broker tests and the SDK interop run use.
#
#   broker.sh up <dir>     generate a lab CA and a server certificate in <dir>, start the broker (plain AMQP on
#                          127.0.0.1:$CFX_PLAIN_PORT, TLS on 127.0.0.1:$CFX_TLS_PORT), wait until it takes logins,
#                          and print the environment the tests read
#                          A second broker requires client certificates (mutual TLS, verify_peer and
#                          fail_if_no_peer_cert, SASL EXTERNAL by common name) on 127.0.0.1:$CFX_MTLS_PORT; the
#                          client certificates the tests use are made here too (PEM, encrypted PKCS#8, PKCS#12, one
#                          for a user the broker does not have and one from a CA it does not trust).
#   broker.sh down         stop and remove both broker containers
#
# Only the container this script names is touched.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
name="${CFX_BROKER_CONTAINER:-voltrus-cfx-interop-broker}"
plain="${CFX_PLAIN_PORT:-35672}"
tls="${CFX_TLS_PORT:-35671}"
mtls="${CFX_MTLS_PORT:-35670}"
name_mtls="${name}-mtls"
image="${CFX_BROKER_IMAGE:-rabbitmq:4-management}"

case "${1:-}" in
  up)
    dir="${2:?broker.sh up <dir>}"
    mkdir -p "$dir/tls"
    # A lab CA and a server certificate for localhost / 127.0.0.1, valid for a day.
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=Voltrus CFX interop CA" \
      -keyout "$dir/tls/ca.key" -out "$dir/tls/ca.pem" 2>/dev/null
    openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" \
      -keyout "$dir/tls/server.key" -out "$dir/tls/server.csr" 2>/dev/null
    printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' > "$dir/tls/ext.cnf"
    openssl x509 -req -in "$dir/tls/server.csr" -CA "$dir/tls/ca.pem" -CAkey "$dir/tls/ca.key" -CAcreateserial \
      -days 1 -extfile "$dir/tls/ext.cnf" -out "$dir/tls/server.pem" 2>/dev/null
    chmod 644 "$dir/tls/server.key"
    # Client certificates: cfx-client (a broker user) as PEM, as an encrypted PKCS#8 key and as PKCS#12; nobody
    # (no such user); and cfx-client again from a CA the broker does not trust.
    client_cert() { # <name> <cn> <ca> <ca key>
      openssl req -newkey rsa:2048 -nodes -subj "/CN=$2" -keyout "$dir/tls/$1.key" -out "$dir/tls/$1.csr" 2>/dev/null
      printf 'extendedKeyUsage=clientAuth\n' > "$dir/tls/client-ext.cnf"
      openssl x509 -req -in "$dir/tls/$1.csr" -CA "$3" -CAkey "$4" -CAcreateserial -days 1 \
        -extfile "$dir/tls/client-ext.cnf" -out "$dir/tls/$1.pem" 2>/dev/null
    }
    client_cert client cfx-client "$dir/tls/ca.pem" "$dir/tls/ca.key"
    client_cert nobody nobody "$dir/tls/ca.pem" "$dir/tls/ca.key"
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=Somewhere else CA" \
      -keyout "$dir/tls/stranger-ca.key" -out "$dir/tls/stranger-ca.pem" 2>/dev/null
    client_cert stranger cfx-client "$dir/tls/stranger-ca.pem" "$dir/tls/stranger-ca.key"
    openssl pkcs8 -topk8 -v2 aes-256-cbc -in "$dir/tls/client.key" -passout pass:key-secret \
      -out "$dir/tls/client-encrypted.key" 2>/dev/null
    openssl pkcs12 -export -in "$dir/tls/client.pem" -inkey "$dir/tls/client.key" -certfile "$dir/tls/ca.pem" \
      -passout pass:p12-secret -out "$dir/tls/client.p12" 2>/dev/null
    docker rm -f "$name" "$name_mtls" >/dev/null 2>&1 || true
    docker run -d --name "$name" \
      -p "127.0.0.1:$plain:5672" -p "127.0.0.1:$tls:5671" \
      -v "$here/rabbitmq.conf:/etc/rabbitmq/conf.d/90-cfx.conf:ro" \
      -v "$here/definitions.json:/etc/rabbitmq/definitions.json:ro" \
      -v "$dir/tls:/etc/rabbitmq/tls:ro" \
      "$image" >/dev/null
    docker run -d --name "$name_mtls" \
      -p "127.0.0.1:$mtls:5671" \
      -v "$here/rabbitmq-mtls.conf:/etc/rabbitmq/conf.d/90-cfx.conf:ro" \
      -v "$here/enabled_plugins:/etc/rabbitmq/enabled_plugins:ro" \
      -v "$here/definitions.json:/etc/rabbitmq/definitions.json:ro" \
      -v "$dir/tls:/etc/rabbitmq/tls:ro" \
      "$image" >/dev/null
    for _ in $(seq 1 90); do
      if docker logs "$name" 2>&1 | grep -q 'Server startup complete' \
        && docker logs "$name_mtls" 2>&1 | grep -q 'Server startup complete'; then
        echo "CFX_BROKER_URL=amqp://127.0.0.1:$plain"
        echo "CFX_BROKER_TLS_URL=amqps://localhost:$tls"
        echo "CFX_BROKER_CA=$dir/tls/ca.pem"
        echo "CFX_BROKER_USER=cfx"
        echo "CFX_BROKER_PASSWORD=cfx-interop"
        echo "CFX_BROKER_MTLS_URL=amqps://localhost:$mtls"
        echo "CFX_BROKER_CLIENT_DIR=$dir/tls"
        exit 0
      fi
      sleep 1
    done
    docker logs "$name" | tail -40 >&2
    docker logs "$name_mtls" | tail -40 >&2
    echo "the broker did not come up" >&2
    exit 1
    ;;
  down)
    docker rm -f "$name" "$name_mtls" >/dev/null 2>&1 || true
    ;;
  *)
    echo "usage: broker.sh up <dir> | down" >&2
    exit 2
    ;;
esac
