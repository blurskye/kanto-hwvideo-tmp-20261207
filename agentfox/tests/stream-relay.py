#!/usr/bin/env python3
"""Stand in for Kanto's picture relay in smokes and measurements.

Listens on a Unix socket for AgentFox engine picture streams (engine patch
0023), starts each one at 60 fps and counts what arrives. With STREAM_RELAY_LAYERS=1
it asks for the page as layers instead (engine patch 0025) and counts layer frames
as pictures, with the tiles' bytes. The running totals
are rewritten to REPORT as JSON after every connection change and every 30
pictures, and once more on SIGTERM.

usage: stream-relay.py SOCKET REPORT
"""
import json
import os
import signal
import socket
import struct
import sys
import threading
import time

FRAME_HEADER = 22
# A layer frame: kind, u64 counter, u64 captured, i32 crop[4].
LAYER_HEADER = 33
LAYERS = os.environ.get("STREAM_RELAY_LAYERS") == "1"
MAX_MESSAGE = 16 * 1024 * 1024
LATENCY_SAMPLES = 20000

path, report = sys.argv[1], sys.argv[2]
lock = threading.Lock()
stats = {
    "connections": 0,
    "open": 0,
    "frames": 0,
    "keys": 0,
    "configs": 0,
    "bytes": 0,
    "encoders": [],
    "errors": [],
    "sizes": [],
    "first_frame_ms": [],
    "mode": "layers" if LAYERS else "video",
    "tiles": 0,
}
latency = []
encode = []
# Monotonic microseconds of every picture's capture, for frame-rate windows.
captures = []


def greeting(body):
    """The engine's greeting (AppendHello in dom/media/platforms/AgentFoxFrame.h):
    u8 version, u8 flags, the encoder's name, then how pictures reach it: the path,
    u8 GPU passes, u8 CPU copies, u8 copy flags. Names are a u8 length and bytes;
    the layers greeting ends after its name."""
    result = {
        "version": body[1] if len(body) > 1 else 0,
        "hardware": len(body) > 2 and bool(body[2] & 1),
    }
    at = 3
    fields = []
    for _ in range(2):
        if at >= len(body) or at + 1 + body[at] > len(body):
            break
        fields.append(body[at + 1 : at + 1 + body[at]].decode(errors="replace"))
        at += 1 + body[at]
    result["name"] = fields[0] if fields else None
    if len(fields) == 2 and at + 3 <= len(body):
        result["copies"] = {
            "path": fields[1],
            "gpu_passes": body[at],
            "cpu_copies": body[at + 1],
            "cpu_convert": bool(body[at + 2] & 1),
        }
    return result


def monotonic_us():
    return time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1000


def percentile(values, share):
    if not values:
        return None
    ordered = sorted(values)
    return round(ordered[min(len(ordered) - 1, int(len(ordered) * share))], 2)


def write_report():
    with lock:
        summary = dict(stats)
        summary["capture_to_relay_ms"] = {
            "p50": percentile(latency, 0.5),
            "p95": percentile(latency, 0.95),
            "max": round(max(latency), 2) if latency else None,
        }
        summary["capture_to_encoded_ms"] = {
            "p50": percentile(encode, 0.5),
            "p95": percentile(encode, 0.95),
        }
        summary["captures_us"] = captures[-4000:]
    temporary = report + ".part"
    with open(temporary, "w") as out:
        json.dump(summary, out)
    os.replace(temporary, report)


def read_exact(connection, size):
    data = bytearray()
    while len(data) < size:
        chunk = connection.recv(size - len(data))
        if not chunk:
            raise EOFError
        data += chunk
    return bytes(data)


def serve(connection):
    opened = time.monotonic()
    first = True
    with lock:
        stats["connections"] += 1
        stats["open"] += 1
    write_report()
    try:
        connection.sendall(b"R\x01" if LAYERS else b"S" + struct.pack("<HI", 60, 8_000_000))
        while True:
            (length,) = struct.unpack("<I", read_exact(connection, 4))
            if not 1 <= length <= MAX_MESSAGE:
                raise ValueError("bad message length %d" % length)
            body = read_exact(connection, length)
            kind = body[:1]
            changed = False
            with lock:
                if kind == b"F" and len(body) > FRAME_HEADER:
                    width, height = struct.unpack_from("<HH", body, 2)
                    captured, encoded = struct.unpack_from("<QQ", body, 6)
                    stats["frames"] += 1
                    stats["keys"] += body[1] != 0
                    stats["bytes"] += len(body) - FRAME_HEADER
                    if [width, height] not in stats["sizes"]:
                        stats["sizes"].append([width, height])
                    if len(latency) < LATENCY_SAMPLES:
                        latency.append((monotonic_us() - captured) / 1000)
                        encode.append((encoded - captured) / 1000)
                    captures.append(captured)
                    del captures[:-20000]
                    if first:
                        first = False
                        stats["first_frame_ms"].append(round((time.monotonic() - opened) * 1000))
                    changed = stats["frames"] % 30 == 0
                elif kind == b"L" and len(body) >= LAYER_HEADER:
                    (captured,) = struct.unpack_from("<Q", body, 9)
                    width, height = struct.unpack_from("<ii", body, 25)
                    stats["frames"] += 1
                    stats["bytes"] += len(body)
                    if [width, height] not in stats["sizes"]:
                        stats["sizes"].append([width, height])
                    if len(latency) < LATENCY_SAMPLES:
                        latency.append((monotonic_us() - captured) / 1000)
                    captures.append(captured)
                    del captures[:-20000]
                    if first:
                        first = False
                        stats["first_frame_ms"].append(round((time.monotonic() - opened) * 1000))
                    changed = stats["frames"] % 30 == 0
                elif kind and kind in b"WGDXT":
                    stats["bytes"] += len(body)
                    stats["tiles"] += kind == b"T"
                elif kind == b"C":
                    stats["configs"] += 1
                elif kind == b"H":
                    stats["encoders"].append(greeting(body))
                    changed = True
                elif kind == b"E":
                    stats["errors"].append(body[1:].decode(errors="replace"))
                    changed = True
            if changed:
                write_report()
    except ValueError as error:
        with lock:
            stats["errors"].append(str(error))
    except (EOFError, OSError):
        pass
    finally:
        connection.close()
        with lock:
            stats["open"] -= 1
        write_report()


def finish(*_):
    write_report()
    os._exit(0)


try:
    os.unlink(path)
except FileNotFoundError:
    pass
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(path)
os.chmod(path, 0o600)
server.listen(16)
signal.signal(signal.SIGTERM, finish)
signal.signal(signal.SIGINT, finish)
write_report()
while True:
    client, _ = server.accept()
    threading.Thread(target=serve, args=(client,), daemon=True).start()
