#!/usr/bin/env python3
"""Local-only DNS, exit-IP HTTP, canary, HTTP(S) CONNECT and SOCKS5 fixtures."""
import base64
import http.server
import socket
import socketserver
import ssl
import struct
import sys
import threading


def dns(host, port, answer, counter):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((host, port))
        while True:
            query, peer = sock.recvfrom(4096)
            print(counter, peer[0])
            name = b"\x06afx-wg\x04test\x00"
            if query[12:12 + len(name)] != name:
                continue
            question = query[12:16 + len(name)]
            is_v4 = question.endswith(b"\x00\x01\x00\x01")
            addr = b"\xc0\x0c\x00\x01\x00\x01" + struct.pack("!IH", 0, 4) + socket.inet_aton(answer)
            header = struct.pack("!HHHHH", 0x8180, 1, int(is_v4), 0, 0)
            sock.sendto(query[:2] + header + question + (addr if is_v4 else b""), peer)


class ExitAddress(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        result = self.client_address[0].encode()
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)


class Proxy(socketserver.StreamRequestHandler):
    def handle(self):
        try:
            if self.server.kind == "socks":
                if not self.socks():
                    return
            elif not self.connect():
                return
            if self.rfile.readline(4096).startswith(b"GET /"):
                self.wfile.write(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\n"
                    b"Content-Length: 11\r\nConnection: close\r\n\r\n192.0.2.123"
                )
                print("proxied", self.server.kind)
        except (OSError, ValueError):
            return

    def connect(self):
        authority = self.rfile.readline(4096).rstrip()
        headers = []
        while (line := self.rfile.readline(4096).rstrip()):
            headers.append(line)
        if (authority != b"CONNECT afx-wg.test:8080 HTTP/1.1"
                or b"Proxy-Authorization: Basic " + base64.b64encode(b"fake:fake-pass") not in headers):
            self.wfile.write(b"HTTP/1.1 403 Denied\r\n\r\n")
            return False
        self.wfile.write(b"HTTP/1.1 200 Connected\r\n\r\n")
        return True

    def socks(self):
        if self.rfile.read(3) != b"\x05\x01\x02":
            return False
        self.wfile.write(b"\x05\x02")
        if self.rfile.read(16) != b"\x01\x04fake\x09fake-pass":
            return False
        self.wfile.write(b"\x01\x00")
        if self.rfile.read(18) != b"\x05\x01\x00\x03\x0bafx-wg.test\x1f\x90":
            return False
        self.wfile.write(b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00")
        return True


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True


mode, host, port, *extra = sys.argv[1:]
port = int(port)
if mode in {"tunnel", "canary"}:
    dns_port = 53 if mode == "tunnel" else port
    counter = "DNS" if mode == "tunnel" else "HOST_DNS"
    threading.Thread(target=dns, args=(host, dns_port, host, counter), daemon=True).start()
    with http.server.ThreadingHTTPServer((host, port), ExitAddress) as server:
        print("ready")
        server.serve_forever()
else:
    with Server((host, port), Proxy) as server:
        server.kind = mode
        if mode == "https":
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.load_cert_chain(*extra)
            server.socket = tls.wrap_socket(server.socket, server_side=True)
        print("ready")
        server.serve_forever()
