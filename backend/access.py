"""Who may connect without the token: the boss's own tailnet."""
from __future__ import annotations

import functools
import ipaddress
import os

TAILNET = "100.64.0.0/10"  # what Tailscale gives its members; nothing on the public internet has an address from here


@functools.lru_cache(maxsize=8)
def _networks(spec: str) -> tuple[ipaddress.IPv4Network | ipaddress.IPv6Network, ...]:
    return tuple(ipaddress.ip_network(part.strip()) for part in spec.split(",") if part.strip())


def trusted(address: str | None) -> bool:
    """Whether the peer is one of his own devices, as its address says.

    ``VELODY_TRUSTED_NETS`` lists the networks whose members need no token, comma separated. It is the tailnet's range
    unless set, and empty when set to nothing: then only the token lets anyone in.
    """
    try:
        ip = ipaddress.ip_address(address or "")
    except ValueError:
        return False
    ip = getattr(ip, "ipv4_mapped", None) or ip
    return any(ip in network for network in _networks(os.environ.get("VELODY_TRUSTED_NETS", TAILNET)))


_networks(os.environ.get("VELODY_TRUSTED_NETS", TAILNET))  # a setting that cannot be read fails here, at startup
