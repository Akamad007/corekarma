"""Validate the coordinator's host-facing listen address."""
import ipaddress
import re
import sys


PRIVATE_NETWORKS = tuple(map(ipaddress.ip_network, (
    "127.0.0.0/8", "::1/128", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7",
)))


def private_bind(host, port):
    address = ipaddress.ip_address(host)
    if getattr(address, "scope_id", None) or not any(address in net for net in PRIVATE_NETWORKS):
        raise ValueError("Use a loopback or unscoped private LAN interface address.")
    if not re.fullmatch(r"[0-9]{1,5}", port) or not 1 <= int(port) <= 65535:
        raise ValueError("Use a TCP port between 1 and 65535.")
    return address


def native_bind(value):
    match = re.fullmatch(r"(?:\[([A-Fa-f0-9:.]+)\]|([0-9.]+)):([0-9]+)", value)
    if not match:
        raise ValueError("Expected IPv4:PORT or [IPv6]:PORT.")
    ipv6, ipv4, port = match.groups()
    address = private_bind(ipv6 or ipv4, port)
    if ipv6 is not None and address.version != 6:
        raise ValueError("Only IPv6 addresses use brackets.")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Supply one POOL_BIND address.")
    try:
        native_bind(sys.argv[1])
    except ValueError as error:
        sys.exit(f"Invalid POOL_BIND. {error}")
