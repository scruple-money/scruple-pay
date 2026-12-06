#!/usr/bin/env bash
set -euo pipefail

# Local development launcher:
#   1. Starts an isolated local `scruple node --network devnet --txindex`
#   2. Prints ready-to-paste devnet wallet, mining, and send commands
#   3. Runs `scruplepay` against that node with clean Ctrl+C teardown

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd)"

SCRUPLE_BIN="${SCRUPLE_BIN:-/home/barry/Projects/scruple/target/release/scruple}"
if [[ ! -x "$SCRUPLE_BIN" ]]; then
    if command -v scruple >/dev/null 2>&1; then
        SCRUPLE_BIN="$(command -v scruple)"
    else
        echo "error: scruple binary not found at '${SCRUPLE_BIN}' and not in PATH." >&2
        echo "hint: build upstream scruple (cargo build --release --bin scruple) or set SCRUPLE_BIN=/path/to/scruple" >&2
        exit 1
    fi
fi

DEV_DATA_DIR="${DEV_DATA_DIR:-${REPO_ROOT}/data/dev-local}"
NODE_DIR="${DEV_DATA_DIR}/node"
APP_DIR="${DEV_DATA_DIR}/app"
NODE_LOG="${DEV_DATA_DIR}/node.log"
DEV_WALLET="${DEV_DATA_DIR}/dev-wallet.json"

SCRUPLE_RPC_PORT="${SCRUPLE_RPC_PORT:-18332}"
SCRUPLE_P2P_PORT="${SCRUPLE_P2P_PORT:-18333}"
SCRUPLEPAY_PORT="${SCRUPLEPAY_PORT:-8080}"
SKIP_FRONTEND_BUILD="${SKIP_FRONTEND_BUILD:-0}"

mkdir -p "$NODE_DIR" "$APP_DIR"

NODE_PID=""
cleanup() {
    local exit_code=$?
    if [[ -n "$NODE_PID" ]] && kill -0 "$NODE_PID" 2>/dev/null; then
        echo ""
        echo "[dev-local] Stopping local scruple devnet node (pid ${NODE_PID})..."
        kill -TERM "$NODE_PID" 2>/dev/null || true
        for _ in $(seq 1 20); do
            if ! kill -0 "$NODE_PID" 2>/dev/null; then
                break
            fi
            sleep 0.25
        done
        if kill -0 "$NODE_PID" 2>/dev/null; then
            kill -KILL "$NODE_PID" 2>/dev/null || true
        fi
        wait "$NODE_PID" 2>/dev/null || true
    fi
    exit "$exit_code"
}
trap cleanup EXIT INT TERM

echo "[dev-local] Starting Scruple devnet node (RPC 127.0.0.1:${SCRUPLE_RPC_PORT}, --txindex)..."
"$SCRUPLE_BIN" node \
    --network devnet \
    --data-dir "$NODE_DIR" \
    --p2p "127.0.0.1:${SCRUPLE_P2P_PORT}" \
    --rpc "127.0.0.1:${SCRUPLE_RPC_PORT}" \
    --no-listen \
    --no-dns-seeds \
    --txindex \
    >"$NODE_LOG" 2>&1 &
NODE_PID=$!

echo "[dev-local] Waiting for node RPC cookie and readiness (log: ${NODE_LOG})..."
ready=0
for _ in $(seq 1 60); do
    if ! kill -0 "$NODE_PID" 2>/dev/null; then
        echo "error: scruple node exited prematurely. Last log lines:" >&2
        tail -n 30 "$NODE_LOG" >&2 || true
        exit 1
    fi
    if [[ -f "${NODE_DIR}/.cookie" ]] \
        && "$SCRUPLE_BIN" info --rpc "127.0.0.1:${SCRUPLE_RPC_PORT}" --data-dir "$NODE_DIR" >/dev/null 2>&1; then
        ready=1
        break
    fi
    sleep 0.25
done

if [[ "$ready" -ne 1 ]]; then
    echo "error: timed out waiting for scruple devnet node RPC on 127.0.0.1:${SCRUPLE_RPC_PORT}" >&2
    tail -n 30 "$NODE_LOG" >&2 || true
    exit 1
fi

if [[ "$SKIP_FRONTEND_BUILD" != "1" ]] && [[ ! -f "${REPO_ROOT}/frontend/dist/index.html" ]]; then
    echo "[dev-local] Building frontend bundle (frontend/dist not found)..."
    (cd "${REPO_ROOT}/frontend" && npm run build)
fi

cat <<EOF

================================================================================
 ScruplePay Local Devnet Ready
================================================================================
  ScruplePay URL : http://127.0.0.1:${SCRUPLEPAY_PORT}
  OpenAPI Spec   : http://127.0.0.1:${SCRUPLEPAY_PORT}/api/v1/openapi.json
  API Docs       : http://127.0.0.1:${SCRUPLEPAY_PORT}/api/docs
  MCP Endpoint   : http://127.0.0.1:${SCRUPLEPAY_PORT}/mcp
  Devnet RPC     : http://127.0.0.1:${SCRUPLE_RPC_PORT} (cookie: ${NODE_DIR}/.cookie)
  Node Log       : ${NODE_LOG}

 Devnet Helper Commands (run in another terminal):
  1. Generate a devnet wallet & derive receiving addresses (repeat \`wallet new\` for pool):
       ${SCRUPLE_BIN} wallet new --wallet ${DEV_WALLET}
       ${SCRUPLE_BIN} wallet list --network devnet --wallet ${DEV_WALLET}

  2. Mine devnet blocks (coinbase matures after 2 blocks on devnet):
       ${SCRUPLE_BIN} mine --network devnet --rpc 127.0.0.1:${SCRUPLE_RPC_PORT} --data-dir ${NODE_DIR} --wallet ${DEV_WALLET} --blocks 5

  3. Pay an invoice (replace <dxsl1...> and <amount>):
       ${SCRUPLE_BIN} send --network devnet --rpc 127.0.0.1:${SCRUPLE_RPC_PORT} --data-dir ${NODE_DIR} --wallet ${DEV_WALLET} --to <dxsl1...> --amount 1.5 --fast-fluff

  Press Ctrl+C to stop both ScruplePay and the devnet node cleanly.
================================================================================

EOF

export SCRUPLEPAY_BIND_ADDR="127.0.0.1:${SCRUPLEPAY_PORT}"
export SCRUPLEPAY_PUBLIC_URL="http://127.0.0.1:${SCRUPLEPAY_PORT}"
export SCRUPLEPAY_DATA_DIR="$APP_DIR"
export SCRUPLEPAY_STATIC_DIR="${REPO_ROOT}/frontend/dist"
export SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS="true"
export SCRUPLE_NODE_MODE="embedded"
export SCRUPLE_NETWORK="devnet"
export SCRUPLE_RPC_URL="http://127.0.0.1:${SCRUPLE_RPC_PORT}"
export SCRUPLE_RPC_COOKIE_PATH="${NODE_DIR}/.cookie"
export RUST_LOG="${RUST_LOG:-scruplepay=info,tower_http=info}"

cd "$REPO_ROOT"
cargo run --bin scruplepay
