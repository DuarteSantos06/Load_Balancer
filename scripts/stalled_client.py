#!/usr/bin/env python3
"""Requests a large file and never reads it, to test the LB's write timeout.

After HOLD seconds it drains the socket: a short response means the LB cut it.
macOS sneaks in a few more KB after ~5s, so expect the cut at 5-11s, not 5s.

Usage: ./scripts/stalled_client.py /big.bin [--port 8080] [--hold 15] [--half-close]
"""
import argparse
import re
import socket
import sys
import time

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("path", help="file to request; must be several MB, or it fits in the kernel buffers")
ap.add_argument("--port", type=int, default=8080)
ap.add_argument("--hold", type=float, default=15, help="seconds to stay without reading")
ap.add_argument("--half-close", action="store_true", help="also close our sending side")
args = ap.parse_args()

s = socket.create_connection(("127.0.0.1", args.port))
s.sendall(f"GET {args.path} HTTP/1.0\r\n\r\n".encode())
if args.half_close:
    s.shutdown(socket.SHUT_WR)
print(f"port {s.getsockname()[1]}: not reading for {args.hold:g}s...", flush=True)
time.sleep(args.hold)

s.settimeout(10)
data = bytearray()
try:
    while chunk := s.recv(65536):
        data += chunk
except OSError as e:
    print(f"socket error while draining: {e}")

head, _, body = bytes(data).partition(b"\r\n\r\n")
length = re.search(rb"content-length: (\d+)", head, re.I)
if not length:
    sys.exit("no Content-Length in the response")
total = int(length[1])
print(f"got {len(body)} of {total} bytes: {'cut by the LB' if len(body) < total else 'NOT cut'}")
sys.exit(len(body) >= total)
