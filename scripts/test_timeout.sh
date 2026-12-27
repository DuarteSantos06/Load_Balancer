#!/usr/bin/env bash
# Tests the backend connect timeout (TcpStream::connect_timeout, 5s) and failover:
#   - 9001 and 9002 are normal backends
#   - 9003 is a "black hole": it listens but never accepts, and its accept
#     queue is full, so the kernel drops new SYNs and the connect hangs
#   - with --algo rb, 1 in 3 requests goes to 9003 first; after ~5s the LB
#     gives up on it and retries on 9001, so the request still succeeds
#
# Usage: ./scripts/test_timeout.sh
set -u

cd "$(dirname "$0")/.."

LB=127.0.0.1:8080
PIDS=()
TMP=$(mktemp -d)
FAILED=0
TIMEOUT=5

cleanup() {
    for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null; done
    wait 2>/dev/null
    rm -rf "$TMP"
}
trap cleanup EXIT

green() { printf '\033[32m%s\033[0m\n' "$*"; }
red()   { printf '\033[31m%s\033[0m\n' "$*"; }
pass()  { green "  ✔ $*"; }
fail()  { red   "  ✘ $*"; FAILED=1; }

cat > "$TMP/backend.py" <<'EOF'
import sys
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
port = int(sys.argv[1])
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        body = f"backend {port}\n".encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass
ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
EOF

# Listens with a tiny backlog, never calls accept(), and fills the queue
# with its own connections until a new connect no longer completes.
cat > "$TMP/blackhole.py" <<'EOF'
import socket, sys, time
port = int(sys.argv[1])
srv = socket.socket()
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("127.0.0.1", port))
srv.listen(0)
fillers = []
for _ in range(64):
    c = socket.socket()
    c.settimeout(0.5)
    try:
        c.connect(("127.0.0.1", port))
        fillers.append(c)
    except (socket.timeout, OSError):
        c.close()
        break
else:
    sys.exit("could not fill the accept queue")
print(f"blackhole ready ({len(fillers)} queued)", flush=True)
while True:
    time.sleep(3600)
EOF

for p in 8080 9001 9002 9003; do
    if lsof -iTCP:"$p" -sTCP:LISTEN >/dev/null 2>&1; then
        red "port $p is already in use — stop whatever is on it and try again"; exit 1
    fi
done

echo "▶ building..."
cargo build --quiet || { red "build failed"; exit 1; }

echo "▶ starting backends 9001, 9002 and black hole 9003"
python3 "$TMP/backend.py" 9001 & PIDS+=($!)
python3 "$TMP/backend.py" 9002 & PIDS+=($!)
python3 "$TMP/blackhole.py" 9003 > "$TMP/bh.log" 2>&1 & PIDS+=($!)

./target/debug/load_balancer --algo rb >"$TMP/lb.log" 2>&1 & PIDS+=($!)

for _ in $(seq 50); do
    grep -q ready "$TMP/bh.log" && nc -z 127.0.0.1 8080 2>/dev/null \
        && nc -z 127.0.0.1 9001 2>/dev/null && nc -z 127.0.0.1 9002 2>/dev/null && break
    sleep 0.2
done
grep -q ready "$TMP/bh.log" || { red "black hole failed: $(cat "$TMP/bh.log")"; exit 1; }

echo
echo "1) 3 sequential requests with round robin -> one hits 9003, times out and fails over"
timeout_hits=0
for i in 1 2 3; do
    out=$(curl -s --max-time 15 -o "$TMP/body" -w '%{http_code} %{time_total}' "http://$LB/")
    code=${out% *}; t=${out#* }
    body=$(tr -d '\n' < "$TMP/body" 2>/dev/null)
    printf '     req %d: code=%s time=%ss body=%s\n' "$i" "$code" "$t" "${body:-<empty>}"
    secs=${t%.*}
    if [[ "$code" != 200 ]]; then
        fail "request failed (code=$code after ${t}s), expected failover to a healthy backend"
    elif (( secs < 1 )); then
        :
    elif (( secs >= TIMEOUT - 1 && secs <= TIMEOUT + 1 )); then
        timeout_hits=$((timeout_hits + 1))
        [[ "$body" == "backend 9001" ]] || fail "failover went to '$body', expected the next backend (9001)"
    else
        fail "request took ${t}s, expected <1s or ~${TIMEOUT}s"
    fi
done
[[ $timeout_hits == 1 ]] && pass "exactly one request waited ~${TIMEOUT}s and then succeeded on another backend" \
                         || fail "expected 1 failover, got $timeout_hits"

echo
echo "2) LB log reports the timeout"
if grep -q "connect to backend 127.0.0.1:9003 failed" "$TMP/lb.log"; then
    pass "$(grep "9003 failed" "$TMP/lb.log" | head -1)"
else
    fail "no timeout message in the log"; sed 's/^/     /' "$TMP/lb.log"
fi

echo
echo "3) The LB still serves requests after the timeout"
out=$(curl -s --max-time 2 "http://$LB/")
[[ "$out" == backend\ 900[12] ]] && pass "response: $out" || fail "unexpected: '$out'"

echo
if [[ $FAILED == 0 ]]; then green "All tests passed"; else red "Some tests failed"; fi
exit $FAILED
