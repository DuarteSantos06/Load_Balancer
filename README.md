# load_balancer

A load balancer in Rust, built step by step, from a simple proxy up to a layer 7 proxy with caching and rate limiting.

## Current state

Layer 4 proxy using only the standard library:

- accepts connections on `0.0.0.0:8080`
- forwards each connection to one of **three hardcoded backends** (`127.0.0.1:9001`, `:9002`, `:9003`)
- picks the backend with **round robin** or **least connections**, chosen at startup with `--algo`
- gives up on a backend that does not accept within **5 seconds** (`connect_timeout`)
- if connecting to a backend fails, picks another with the same algorithm (up to 5 attempts, never the one that just failed)
- one thread per client, copying both directions concurrently
- closes a connection after **5 seconds** without progress in either direction (`IDLE_TIMEOUT`, a lab value; 30–120s is realistic)
- accepts at most `--max-conns` connections at once (default 60); extra ones are closed immediately

```
                               ┌──▶ backend :9001
client ──▶ load_balancer :8080 ├──▶ backend :9002
                               └──▶ backend :9003
```

| File | Contents |
|---|---|
| `src/load_balancer.rs` | startup, backend selection, failover, relaying |
| `src/chunk.rs` | reads and writes that check for idleness every second |
| `src/activity.rs` | last-activity clock shared by both directions |
| `src/limits.rs` | connection cap and rate-limited logging |
| `src/helpers.rs` | connection shutdown and logging |

## Running

Start the three backends, each in its own terminal (or in the background):

```sh
python3 -m http.server 9001
python3 -m http.server 9002
python3 -m http.server 9003
```

Start the load balancer, choosing the algorithm with `--algo`:

```sh
cargo run -- --algo rb   # round robin
cargo run -- --algo lc   # least connections
cargo run                # no flag: least connections
```

The `--` separates cargo's arguments from the program's. Any other value for `--algo` prints an error and exits with code 1.

Each connection uses 4 file descriptors, so keep `--max-conns` under `(ulimit -n - 5) / 4` (e.g. 48 for `ulimit -n 200`).

Then send requests:

```sh
curl -v localhost:8080
```

`curl` should print the directory listing served by Python. The load balancer logs which backend handled each connection, e.g. `[down] 127.0.0.1:9002 → 127.0.0.1:54321: 1234 bytes`.

## Testing

```sh
./scripts/test.sh
```

The script builds the project, starts three test backends and the load balancer (with `--algo lc`), runs the scenarios below and cleans everything up at the end. Ports 8080 and 9001–9003 must be free.

1. A simple request goes through the LB.
2. 6 slow requests in parallel are spread 2 per backend.
3. Least connections: with 2 backends busy on long requests, fast requests all go to the free one.
4. Load: 200 requests, 20 in parallel, all return `200 OK`.

It exits with code 0 if every test passes and 1 otherwise.

```sh
./scripts/test_timeout.sh
```

Tests the connect timeout and failover: a request sent to an unresponsive backend waits ~5s, then succeeds on another backend.

```sh
./scripts/stalled_client.py /big.bin
```

Requests a file through a running load balancer and never reads it, to test the idle timeout on writes. The file must be several MB and in the folder the backends serve. The load balancer should log `closed: idle for 5s (write stalled)`; on macOS this usually takes about 11s, because the kernel still accepts a few KB after the client stalls.

## Known limitations

- Relaying only finishes when a side closes the connection, so keep-alive connections stay open until the idle timeout.
- A backend that takes over 5s to start responding is cut as idle, and so are some very slow readers.
- A client that keeps trickling data (e.g. sending 1 byte/s) is never idle, so it can hold a connection open.
- The connection cap is global: one client can take every slot.
- The backend list is hardcoded.
- No health checks: a dead backend keeps getting picked, adding up to 5s per request.

## Roadmap

Each item is meant to be one small commit.

### Phase 1: simple proxy
- [x] Accept connections and forward to a hardcoded backend
- [x] One thread per client
- [x] Copy both directions concurrently (`try_clone` + two threads)
- [x] Handle backend connection errors with clear messages

### Phase 2: multiple backends
- [x] Backend list (`Vec<SocketAddr>`) instead of a single address
- [ ] Load backends from a config file
- [x] Round-robin policy
- [x] Least-connections policy

### Phase 3: failure handling
- [x] Timeout on `connect`
- [x] Retry on another backend if the connection fails
- [x] Idle timeout, including stalled writes
- [x] Global connection cap
- [x] Back off when `accept` fails (e.g. out of file descriptors)
- [ ] Per-IP connection cap
- [ ] Periodic background health checks
- [ ] Remove and restore backends from rotation based on health

### Phase 4: consistent hashing
- [ ] Hash ring with virtual nodes
- [ ] Pick the backend by client address
- [ ] Test: adding a backend only remaps ~1/N of clients

### Phase 5: layer 7
- [ ] Move to Tokio
- [ ] Parse requests with `hyper`
- [ ] Add a header with the original client address
- [ ] Rate limiter (token bucket per client)
- [ ] Response cache with expiration

### Phase 6: benchmarking
- [ ] Load tests with `oha` or `wrk`
- [ ] Results (requests/s and latency) in this README

### Phase 7 (optional): direct server return
- [ ] Test environment with network namespaces
- [ ] Stepping stone: MAC rewriting on the same local network (validates packet capture, flow hashing and backend setup before adding tunnels)
- [ ] Layer 3 balancer with IP-in-IP encapsulation
- [ ] Backends decapsulate via kernel tunnel interface
- [ ] Run in front of multiple proxy instances
