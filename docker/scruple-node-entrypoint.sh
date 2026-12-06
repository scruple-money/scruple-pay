#!/bin/sh
set -eu

NETWORK="${SCRUPLE_NETWORK:-mainnet}"
DATA_DIR="${SCRUPLE_DATA_DIR:-/data}"
P2P_PORT="${SCRUPLE_P2P_PORT:-18333}"
RPC_PORT="${SCRUPLE_RPC_PORT:-18332}"
RPC_COOKIE="${SCRUPLE_RPC_COOKIE:-/cookie/.cookie}"

if [ -n "${SCRUPLE_PEERS:-}" ]; then
    OLD_IFS="$IFS"
    IFS=','
    for peer in $SCRUPLE_PEERS; do
        peer_trimmed=$(printf '%s' "$peer" | tr -d '[:space:]')
        if [ -n "$peer_trimmed" ]; then
            set -- --peer "$peer_trimmed" "$@"
        fi
    done
    IFS="$OLD_IFS"
fi

case "${SCRUPLE_NO_DNS_SEEDS:-false}" in
    1|true|TRUE|yes|YES)
        set -- --no-dns-seeds "$@"
        ;;
esac

case "${SCRUPLE_NO_LISTEN:-false}" in
    1|true|TRUE|yes|YES)
        set -- --no-listen "$@"
        ;;
esac

if [ -n "${SCRUPLE_EXTERNAL_ADDR:-}" ]; then
    set -- --external-addr "$SCRUPLE_EXTERNAL_ADDR" "$@"
fi

exec /usr/local/bin/scruple node \
    --network "$NETWORK" \
    --data-dir "$DATA_DIR" \
    --p2p "0.0.0.0:${P2P_PORT}" \
    --rpc "0.0.0.0:${RPC_PORT}" \
    --rpc-cookie "$RPC_COOKIE" \
    --txindex \
    "$@"
