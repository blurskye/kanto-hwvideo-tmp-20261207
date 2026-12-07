"""Select a managed fixture's disposable loopback port."""
import errno
import socket


def managed_loopback_port(port=0):
    # Keep IPv4 reserved until we have checked the same port on IPv6. A
    # competing bind after release still fails at daemon startup.
    with socket.socket(socket.AF_INET) as ipv4:
        ipv4.bind(("127.0.0.1", port))
        port = ipv4.getsockname()[1]
        try:
            with socket.socket(socket.AF_INET6) as ipv6:
                ipv6.bind(("::1", port))
        except OSError as error:
            # Same exceptions as daemon installation::optional_ipv6_unavailable.
            if error.errno not in (errno.EADDRNOTAVAIL, errno.EAFNOSUPPORT, errno.EPROTONOSUPPORT):
                raise
    return port
