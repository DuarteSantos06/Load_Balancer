#!/usr/bin/env bash
# End-to-end test for the load balancer:
#   - starts 3 Python backends (9001, 9002, 9003) that reply with their name
#   - builds and starts the load balancer (:8080)
#   - runs a few scenarios and shows where each request went
#
# Usage: ./scripts/test.sh
set -u

cd "$(dirname "$0")/.."

LB=127.0.0.1:8080
PORTS=(9001 9002 9003)
PIDS=()
TMP=$(mktemp -d)
FAILED=0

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

# Test backend: replies "backend <port>"; ?delay=N waits N seconds first.
# HTTP/1.0 => closes the connection at the end (the LB needs that to finish relaying).
cat > "$TMP/backend.py" <<'EOF'
import sys, time
from http.server import ThreadingHTTPServer, BaseHTTPRequestHandler
from urllib.parse import urlparse, parse_qs

port = int(sys.argv[1])

class H(BaseHTTPRequestHandler):
    def do_GET(self):
        q = parse_qs(urlparse(self.path).query)
        time.sleep(float(q.get("delay", ["0"])[0]))
        body = f"backend {port}\n".encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass

ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
EOF

# --- preconditions -----------------------------------------------------------
for p in 8080 "${PORTS[@]}"; do
    if lsof -iTCP:"$p" -sTCP:LISTEN >/dev/null 2>&1; then
        red "port $p is already in use — stop whatever is on it and try again"; exit 1
    fi
done

echo "▶ building..."
cargo build --quiet || { red "build failed"; exit 1; }

echo "▶ starting backends ${PORTS[*]}"
for p in "${PORTS[@]}"; do
    python3 "$TMP/backend.py" "$p" & PIDS+=($!)
done

echo "▶ starting load balancer (log at $TMP/lb.log)"
./target/debug/load_balancer --algo lc >"$TMP/lb.log" 2>&1 & PIDS+=($!)

wait_port() {
    for _ in $(seq 50); do
        nc -z 127.0.0.1 "$1" 2>/dev/null && return 0
        sleep 0.1
    done
    red "port $1 never opened"; exit 1
}
for p in 8080 "${PORTS[@]}"; do wait_port "$p"; done

req() { curl -s --max-time 10 "http://$LB/${1:-}"; }

# --- 1. simple request -------------------------------------------------------
echo
echo "1) A simple request goes through the LB"
out=$(req)
if [[ "$out" == backend\ 900? ]]; then pass "response: $out"; else fail "unexpected response: '$out'"; fi

# --- 2. concurrent requests spread across backends ---------------------------
echo
echo "2) 6 slow requests in parallel -> expect 2 on each backend"
for i in $(seq 6); do req "?delay=1" > "$TMP/c$i" & done
wait_jobs() { for j in $(jobs -p); do [[ " ${PIDS[*]} " == *" $j "* ]] || wait "$j"; done; }
wait_jobs
dist=$(cat "$TMP"/c* | sort | uniq -c)
echo "$dist" | sed 's/^/     /'
if [[ $(echo "$dist" | awk '$1==2' | wc -l | tr -d ' ') == 3 ]]; then
    pass "balanced distribution"
else
    fail "unbalanced distribution"
fi

# --- 3. least connections ----------------------------------------------------
echo
echo "3) Least connections: 2 long requests keep 2 backends busy,"
echo "   so the following fast requests should all go to the 3rd"
req "?delay=3" > "$TMP/long1" &
sleep 0.2
req "?delay=3" > "$TMP/long2" &
sleep 0.2
fast=()
for i in $(seq 5); do fast+=("$(req)"); done
wait_jobs
busy=$(cat "$TMP/long1" "$TMP/long2" | sort | tr '\n' ' ')
echo "     long:  $busy"
echo "     fast: $(printf '%s\n' "${fast[@]}" | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
uniq_fast=$(printf '%s\n' "${fast[@]}" | sort -u)
if [[ $(echo "$uniq_fast" | wc -l | tr -d ' ') == 1 && "$busy" != *"$uniq_fast"* ]]; then
    pass "all fast requests went to the free backend ($uniq_fast)"
else
    fail "fast requests went to busy backends"
fi

# --- 4. load -----------------------------------------------------------------
echo
echo "4) 200 requests, 20 in parallel"
start=$(date +%s)
seq 200 | xargs -P 20 -I{} curl -s --max-time 10 -o /dev/null -w '%{http_code}\n' "http://$LB/" > "$TMP/load"
elapsed=$(( $(date +%s) - start ))
ok=$(grep -c '^200$' "$TMP/load")
echo "     $ok/200 returned 200 OK in ${elapsed}s"
if [[ $ok == 200 ]]; then pass "no errors"; else fail "$((200 - ok)) requests failed"; fi

# --- result ------------------------------------------------------------------
echo
if grep -qi error "$TMP/lb.log"; then
    echo "errors in the LB log:"; grep -i error "$TMP/lb.log" | head -5 | sed 's/^/     /'
fi
if [[ $FAILED == 0 ]]; then green "All tests passed"; else red "Some tests failed"; fi
exit $FAILED
