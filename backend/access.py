"""Who may connect without the token: the devices the boss has named by their address, and nobody until he has."""
from __future__ import annotations

import ipaddress
import os
from pathlib import Path

NETS_FILE = Path.home() / ".config/velody/trusted-nets"  # beside the token; his addresses are nobody else's business

_networks: tuple[ipaddress.IPv4Network | ipaddress.IPv6Network, ...] = ()


def load(file: Path = NETS_FILE) -> None:
    """Read at startup who is trusted: one address or network per line of the file, or what ``VELODY_TRUSTED_NETS`` lists,
    comma separated, in its place (nobody, when it is set to nothing). What cannot be read is an error, never a guess."""
    global _networks
    spec = os.environ.get("VELODY_TRUSTED_NETS")
    lines = _lines(file) if spec is None else spec.split(",")
    _networks = tuple(ipaddress.ip_network(net) for line in lines if (net := line.split("#")[0].strip()))


def _lines(file: Path) -> list[str]:
    try:
        with file.open(encoding="utf-8") as f:
            if os.fstat(f.fileno()).st_mode & 0o022:
                raise PermissionError(f"{file} can be written by others than its owner: chmod 600 it")
            return f.read().splitlines()
    except FileNotFoundError:
        return []


def trusted(address: str | None) -> bool:
    """Whether the peer is a device he has named. Never this machine itself, whatever network holds it: a tunnel or proxy
    that ends here has its address too."""
    try:
        ip = ipaddress.ip_address(address or "")
    except ValueError:
        return False
    ip = getattr(ip, "ipv4_mapped", None) or ip
    return not ip.is_loopback and any(ip in network for network in _networks)
