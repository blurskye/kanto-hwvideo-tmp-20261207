#!/usr/bin/env bash
# Local-only fixtures. Requires a built AgentFox and its packaged Firefox engine.
set -euo pipefail
umask 077
: "${AGENTFOX_BIN:?set AGENTFOX_BIN to the release binary}"
: "${AGENTFOX_ENGINE_BROWSER:?set AGENTFOX_ENGINE_BROWSER to the packaged Firefox}"
BIN=$(realpath "$AGENTFOX_BIN")
FIXTURE=$(realpath "$(dirname "${BASH_SOURCE[0]}")/network-isolation-fixture.py")
AGENTFOX_ENGINE_BROWSER=$(realpath "$AGENTFOX_ENGINE_BROWSER")
[[ -x $BIN && -x $AGENTFOX_ENGINE_BROWSER ]]
D=$(mktemp -d /tmp/afx-smoke.XXXXXX)
phase=setup
pids=()
cleanup() {
    rc=$?
    if (( rc != 0 )); then
        echo "network smoke failed at $phase (uid $(id -u))" >&2
        for f in "$D"/*.log; do [[ ! -f $f ]] || tail -n 30 "$f" >&2; done
        # afx --json writes its error to stdout, which each phase saves as *.info.
        for f in "$D"/*.info; do [[ ! -f $f ]] || { echo "== ${f##*/}"; tail -c 2000 "$f"; echo; } >&2; done
    fi
    for p in "${pids[@]}"; do kill "$p" 2>/dev/null || :; done
    for p in "${pids[@]}"; do wait "$p" 2>/dev/null || :; done
    rm -rf -- "$D"
}
trap cleanup EXIT
cd "$D"
export HOME="$D/home"
mkdir -m 700 "$HOME"
export AGENTFOX_ENGINE_BROWSER
export AGENTFOX_STATE_DIR="$D/state" AGENTFOX_PORT=$(( 47000 + RANDOM % 2000 ))
export AGENTFOX_HOST=127.0.0.1 AGENTFOX_NET_CHECK_URL=http://afx-wg.test:8080/ AGENTFOX_TIMEOUT=55
export AGENTFOX_PROXY_CA_FILE="$D/ca.pem"
export AGENTFOX_REVIEW_SECRET=canary-do-not-inherit
unset AGENTFOX_TOKEN AGENTFOX_IDLE_TIMEOUT AGENTFOX_PROXY_PASSWORD AGENTFOX_PROXY_USERNAME
WG_PORT=$(( 20000 + RANDOM % 2500 ))
OVPN_PORT=$(( 22500 + RANDOM % 2500 ))
CANARY_PORT=$(( 25000 + RANDOM % 3000 ))
PROXY_PORT=$(( 31000 + RANDOM % 2500 ))
export WG_PORT OVPN_PORT CANARY_PORT
wg genkey >s.key; wg pubkey <s.key >s.pub
wg genkey >c.key; wg pubkey <c.key >c.pub

wait_pattern() {
    for _ in $(seq 150); do
        if grep -q -- "$1" "$2" 2>/dev/null; then return 0; fi
        sleep 0.05
    done
    echo "timed out waiting for $1 in $2" >&2; return 1
}

openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=AgentFox-Smoke-CA \
    -addext basicConstraints=critical,CA:TRUE -keyout ca.key -out ca.pem >pki.log 2>&1
for name in server client; do
    eku="${name}Auth"
    printf 'basicConstraints=critical,CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=%s\nsubjectAltName=IP:127.0.0.1\n' "$eku" > "$name.ext"
    openssl req -newkey rsa:2048 -nodes -subj "/CN=$name" -keyout "$name.key" -out "$name.csr" >>pki.log 2>&1
    openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 \
        -extfile "$name.ext" -out "$name.pem" >>pki.log 2>&1
done

# A real host listener: establish positive controls by IP, hostname and a DNS packet.
python3 -u "$FIXTURE" canary 127.0.0.1 "$CANARY_PORT" >canary.log 2>&1 &
pids+=("$!")
wait_pattern '^ready$' canary.log
for host in 127.0.0.1 localhost; do
    [[ $(curl -fsS --noproxy '*' -m2 "http://$host:$CANARY_PORT/") == 127.0.0.1 ]]
done
dns_probe() {
    python3 - "$1" "$CANARY_PORT" <<'PY'
import socket, sys
try:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.sendto(b"AgentFox DNS canary", (sys.argv[1], int(sys.argv[2])))
except OSError:
    pass
PY
}
dns_probe 127.0.0.1
wait_pattern '^HOST_DNS ' canary.log
canary_baseline=$(grep -c 'GET / ' canary.log)
dns_baseline=$(grep -c '^HOST_DNS ' canary.log)

mkfifo srv.fifo
unshare --user --map-root-user --net -- sh -c 'echo $$ >srv.pid; exec cat srv.fifo >/dev/null' &
pids+=("$!")
wait_pattern '^[0-9]' srv.pid
exec {holder_fd}>srv.fifo
server_pid=$(<srv.pid)
srv() { nsenter --user --net --preserve-credentials -t "$server_pid" -- "$@"; }
slirp4netns --configure --mtu=1500 --api-socket="$D/srv.sock" --ready-fd=3 "$server_pid" tap0 3>srv.ready >srv.slirp.log 2>&1 &
pids+=("$!")
for _ in $(seq 150); do [[ ! -s srv.ready ]] || break; sleep 0.05; done
[[ -s srv.ready ]]
python3 - <<'PY'
import json, os, socket
for var, guest in (("WG_PORT", 51820), ("OVPN_PORT", 51821)):
    with socket.socket(socket.AF_UNIX) as s:
        s.connect("srv.sock")
        s.sendall(json.dumps({"execute":"add_hostfwd","arguments":{
            "proto":"udp","host_addr":"127.0.0.1","host_port":int(os.environ[var]),
            "guest_addr":"10.0.2.100","guest_port":guest}}).encode())
        s.shutdown(socket.SHUT_WR)
        assert "return" in json.loads(s.recv(4096))
PY
srv ip link add wg0 type wireguard
srv wg set wg0 listen-port 51820 private-key s.key peer "$(<c.pub)" allowed-ips 10.99.0.2/32
srv ip addr add 10.99.0.1/24 dev wg0
srv ip link set wg0 up
nsenter --user --net --preserve-credentials -t "$server_pid" -- \
    python3 -u "$FIXTURE" tunnel 10.99.0.1 8080 >tunnel.log 2>&1 &
pids+=("$!")
wait_pattern '^ready$' tunnel.log

cat >client.conf <<EOF
[Interface]
PrivateKey = $(<c.key)
Address = 10.99.0.2/32
DNS = 10.99.0.1
[Peer]
PublicKey = $(<s.pub)
AllowedIPs = 0.0.0.0/0
Endpoint = 127.0.0.1:$WG_PORT
PersistentKeepalive = 5
EOF

afx() { "$BIN" --json "$@"; }
start_daemon() {
    "$BIN" daemon >>daemon.log 2>&1 &
    daemon=$!
    pids+=("$daemon")
    for _ in $(seq 150); do
        if curl -fsS --noproxy '*' -m1 "http://127.0.0.1:$AGENTFOX_PORT/health" >/dev/null 2>&1; then return 0; fi
        if ! kill -0 "$daemon" 2>/dev/null; then break; fi
        sleep 0.05
    done
    echo "daemon did not become healthy" >&2; return 1
}

children() { ps -o pid= --ppid "$1" 2>/dev/null | awk '{print $1}'; }
helpers() {
    browser_pid=$(jq -r '.session.diagnostics.browserPid' "$1")
    holder_pid=$(ps -o pid=,args= --ppid "$daemon" | awk '/__netns-hold/{print $1; exit}')
    [[ -n $holder_pid ]]
    holder_dir=$(tr '\0' '\n' < "/proc/$holder_pid/cmdline" | tail -n 1)
    [[ $holder_dir == /tmp/afx-net.?????? && -d $holder_dir ]]
}
wait_gone() {
    for _ in $(seq 100); do
        local remaining=0
        for process in "$@"; do
            if [[ -r /proc/$process/stat ]] && ! grep -qE '^.*\) Z ' "/proc/$process/stat" 2>/dev/null; then remaining=1; fi
        done
        if (( ! remaining )) && [[ ! -e $holder_dir && ! -e ${capsule_dir:-/dev/null/none} ]]; then return 0; fi
        sleep 0.05
    done
    echo "helpers or runtime paths survived: $* $holder_dir ${capsule_dir:-}" >&2; return 1
}
inside() {
    nsenter --user --net --mount --preserve-credentials -t "$browser_pid" -- "$@"
}
assert_no_canary() {
    # Browser navigation exercises its configured path; shell probes deliberately
    # bypass SOCKS but remain inside the very same network and resolver mounts.
    for host in 127.0.0.1 localhost; do
        timeout 4 "$BIN" --json open "http://$host:$CANARY_PORT/" >/dev/null 2>&1 || :
        if inside curl -fsS --noproxy '*' -m1 "http://$host:$CANARY_PORT/" >/dev/null 2>&1; then
            echo "direct canary was reachable by $host" >&2; return 1
        fi
    done
    if inside curl -fsS --noproxy '*' -m1 "http://10.0.2.2:$CANARY_PORT/" >/dev/null 2>&1; then
        echo "slirp gateway forwarded direct traffic" >&2; return 1
    fi
    inside bash -c "$(declare -f dns_probe); CANARY_PORT=$CANARY_PORT; dns_probe 127.0.0.1; dns_probe 10.0.2.2"
    sleep 0.15
    [[ $(grep -c 'GET / ' canary.log) == "$canary_baseline" ]]
    [[ $(grep -c '^HOST_DNS ' canary.log) == "$dns_baseline" ]]
}
assert_network() {
    afx net check | jq -e --arg ip "$1" '.network.exit_ip == $ip and
        .network.last_check.webrtc == "disabled" and
        .network.last_check.dns == "hostname_reached_resolver_not_attributed"'
}
assert_rejected_peer() {
    python3 - "$holder_dir/socks" <<'PY'
import socket, sys
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(2)
    sock.connect(sys.argv[1])
    try:
        sock.sendall(b"\x05\x01\x00")
        assert sock.recv(2) == b"", "foreign same-user peer got a SOCKS response"
    except (BrokenPipeError, ConnectionResetError):
        pass
PY
}

start_daemon
phase=wireguard
afx --headless --account test --vpn "wireguard:$D/client.conf" --persist-network session open >wg.info
jq -e '.session.network.mode == "wireguard" and .session.launch_options.vpn == "wireguard"' wg.info
[[ $(stat -c '%a' "$AGENTFOX_STATE_DIR/restore/test/network.json") == 600 ]]
assert_network 10.99.0.2
wait_pattern '^DNS 10\.99\.0\.2$' tunnel.log
if afx --proxy direct session open; then echo "live network conflict was ignored" >&2; exit 1; fi
helpers wg.info
slirp_pid=$(ps -o pid=,args= --ppid "$daemon" | awk '/slirp4netns/{print $1; exit}')
[[ -n $slirp_pid ]]
[[ $(readlink "/proc/$browser_pid/ns/net") == "$(readlink "/proc/$holder_pid/ns/net")" ]]
inside ip -4 route get 10.0.2.3 | grep -q 'dev wg0'
routes=$(inside ip route show table main; inside ip -6 route show table all)
! grep -q 'dev tap0\b' <<< "$routes"
[[ $(inside grep '^nameserver ' /etc/resolv.conf) == "nameserver 10.99.0.1" ]]
if tr '\0' '\n' < "/proc/$browser_pid/environ" | grep -q AGENTFOX_REVIEW_SECRET; then
    echo "daemon secret inherited by the browser" >&2; exit 1
fi
srv ip link set wg0 down
inside ip link set wg0 down
afx net check | jq -e '.network.exit_ip == null and .network.leak_check == "inconclusive"'
assert_no_canary
afx session close >/dev/null
wait_gone "$holder_pid" "$slirp_pid" "$browser_pid"

phase=openvpn
if command -v openvpn >/dev/null && [[ -c /dev/net/tun ]]; then
    nsenter --user --net --preserve-credentials -t "$server_pid" -- openvpn \
        --dev tun-test --proto udp4 --port 51821 --topology subnet \
        --server 10.98.0.0 255.255.255.0 --ca ca.pem --cert server.pem --key server.key \
        --dh none --disable-dco --push 'dhcp-option DNS 10.98.0.1' >openvpn.log 2>&1 &
    pids+=("$!")
    wait_pattern 'Initialization Sequence Completed' openvpn.log
    nsenter --user --net --preserve-credentials -t "$server_pid" -- \
        python3 -u "$FIXTURE" tunnel 10.98.0.1 8080 >openvpn-dns.log 2>&1 &
    pids+=("$!")
    wait_pattern '^ready$' openvpn-dns.log
    cat >client.ovpn <<EOF
client
dev tun
proto udp
remote 127.0.0.1 $OVPN_PORT
ca ca.pem
cert client.pem
key client.key
EOF
    afx --headless --vpn "openvpn:$D/client.ovpn" session open >openvpn.info
    helpers openvpn.info
    [[ $(inside grep '^nameserver ' /etc/resolv.conf) == "nameserver 10.98.0.1" ]]
    afx net check | jq -e '.network.mode == "openvpn" and (.network.exit_ip | startswith("10.98.0."))'
    wait_pattern '^DNS 10\.98\.0\.' openvpn-dns.log
    afx session close >/dev/null
    wait_gone "$holder_pid" "$browser_pid"
else
    echo "SKIP OpenVPN integration: openvpn or /dev/net/tun unavailable"
fi

for kind in http https socks; do
    phase=proxy-$kind
    if [[ $kind == socks ]]; then scheme=socks5; else scheme=$kind; fi
    python3 -u "$FIXTURE" "$kind" 127.0.0.1 "$PROXY_PORT" server.pem server.key >"$kind.log" 2>&1 &
    proxy=$!
    pids+=("$proxy")
    wait_pattern '^ready$' "$kind.log"
    url="$scheme://fake@127.0.0.1:$PROXY_PORT"
    if [[ $kind == socks ]]; then
        printf '%s\n' fake-pass | afx --headless --proxy "$url" --proxy-password-stdin session open >proxy.info
    else
        AGENTFOX_PROXY_PASSWORD=fake-pass afx --headless --account "proxy-$kind" --proxy "$url" --persist-network session open >proxy.info
    fi
    helpers proxy.info
    afx identity list >proxy.identities
    ! grep -Eq 'fake(-pass)?' proxy.info proxy.identities
    assert_network 192.0.2.123
    wait_pattern "^proxied $kind" "$kind.log"
    assert_rejected_peer
    assert_no_canary
    if [[ $kind == https ]]; then
        afx session close >/dev/null
        afx --headless --account "proxy-$kind" --use-account-network session open >proxy.info
        helpers proxy.info
        assert_network 192.0.2.123
    fi
    # Remove the relay listener and close active upstream streams. This
    # exercises listener failure without killing the whole broker.
    rm -- "$holder_dir/socks"
    kill "$proxy"; wait "$proxy" || :
    afx net check | jq -e '.network.exit_ip == null and .network.leak_check == "inconclusive"'
    assert_no_canary
    afx session close >/dev/null
    wait_gone "$holder_pid" "$browser_pid"
done

phase=crash-browser
render=(--headless)
if command -v "${AGENTFOX_WESTON:-weston}" >/dev/null && compgen -G '/dev/dri/renderD*' >/dev/null; then
    render=(--virtual)
else
    echo "SKIP real Weston crash variant: Weston or DRM render node unavailable"
fi
srv ip link set wg0 up
afx "${render[@]}" --account test --use-account-network session open >crash.info
helpers crash.info
capsule_pid=$(jq -r '.session.diagnostics.capsulePid // empty' crash.info)
capsule_dir=
if [[ -n $capsule_pid ]]; then
    capsule_dir=$(tr '\0' '\n' < "/proc/$capsule_pid/environ" | sed -n 's/^XDG_RUNTIME_DIR=//p')
    [[ $capsule_dir == /tmp/agentfox-wayland-* && -d $capsule_dir ]]
fi
mapfile -t observed < <(children "$daemon")
init=$(children "$browser_pid")
engine=$(children "$init")
[[ $init =~ ^[0-9]+$ && $engine =~ ^[0-9]+$ ]]
kill -9 "$engine"
wait_gone "${observed[@]}" "$init" "$engine"
afx session close >/dev/null 2>&1 || :

phase=crash-daemon
afx "${render[@]}" --account test --use-account-network session open >crash.info
helpers crash.info
capsule_pid=$(jq -r '.session.diagnostics.capsulePid // empty' crash.info)
if [[ -n $capsule_pid ]]; then
    capsule_dir=$(tr '\0' '\n' < "/proc/$capsule_pid/environ" | sed -n 's/^XDG_RUNTIME_DIR=//p')
fi
mapfile -t observed < <(children "$daemon")
init=$(children "$browser_pid")
engine=$(children "$init")
kill -9 "$daemon"
wait "$daemon" || :
wait_gone "${observed[@]}" "$init" "$engine"
echo "PASS uid=$(id -u): WireGuard and DNS, kill switches, authenticated HTTP(S)/SOCKS, peer rejection, persistence and crash teardown"
