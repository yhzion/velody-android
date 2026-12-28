"""The sealed world one side of a comparison lives in.

    unshare -nmpf --mount-proc --kill-child -- python3 -B world.py HOME KEEP [KEEP ...] -- program ...

To be started by root of a user namespace (``check.py`` makes it), in network, mount and process spaces of its own. There: the network
has nothing but ``lo``, on which every outside name leads to one global-looking address; every home, /tmp and /run are empty (his
settings, keys and data; the sockets of the machine's daemons, and a unix socket crosses a network space); HOME is an empty room of its
own, and the program gets no capability. The folders ``KEEP`` alone stay to be seen where they were.
"""

import os
import subprocess
import sys
from pathlib import Path

OUTSIDE = "93.184.215.14"  # global for CPython's ipaddress and for velody-out, and on nothing but lo here
EMPTIED = ("/tmp", "/home", "/root", "/run")


def run(*command):
    subprocess.run(command, check=True, stdin=subprocess.DEVNULL, timeout=30)


def tmpfs(at):
    run("/usr/bin/mount", "-t", "tmpfs", "-o", "mode=0755", "tmpfs", str(at))


def bind_text(at, text, room):
    """``at`` (a file of the machine) reads ``text`` from now on, here alone."""
    own = room / at.strip("/").replace("/", "-")
    own.write_text(text)
    target = Path(at).resolve()
    if not target.exists():  # a link into /run, which is empty now
        target.parent.mkdir(parents=True, exist_ok=True)
        target.touch()
    run("/usr/bin/mount", "--bind", str(own), str(target))


def enter(home, keeps):
    os.umask(0o022)  # as a service's, whatever the one who started the judge had
    if {line.split(":")[0].strip() for line in Path("/proc/net/dev").read_text().splitlines()[2:]} != {"lo"}:
        sys.exit("world: not in a network space of its own")
    keeps = sorted(keeps, key=lambda keep: len(keep.parts))  # a folder before what lies in it
    tmpfs("/mnt")
    for number, keep in enumerate(keeps):
        Path(f"/mnt/{number}").mkdir()
        run("/usr/bin/mount", "--rbind", str(keep), f"/mnt/{number}")
    for top in EMPTIED:
        if Path(top).is_dir():
            tmpfs(top)
    for number, keep in enumerate(keeps):
        keep.mkdir(parents=True, exist_ok=True)
        run("/usr/bin/mount", "--rbind", f"/mnt/{number}", str(keep))
    home.mkdir(exist_ok=True)
    tmpfs(home)
    texts = keeps[0] if keeps[0].is_relative_to("/tmp") else Path("/tmp")
    bind_text("/etc/hosts", "127.0.0.1 localhost\n::1 localhost\n", texts)
    bind_text("/etc/resolv.conf", "nameserver 127.0.0.1\noptions timeout:2 attempts:1\n", texts)
    # nss-resolve and mdns ask daemons over unix sockets; names are files and the name server of this world, nothing else.
    bind_text("/etc/nsswitch.conf", "passwd: files\ngroup: files\nhosts: files dns\n", texts)
    run("/usr/sbin/ip", "link", "set", "lo", "up")
    run("/usr/sbin/ip", "addr", "add", OUTSIDE + "/32", "dev", "lo")
    Path("/proc/sys/net/ipv4/ip_unprivileged_port_start").write_text("0")


if __name__ == "__main__":
    at = sys.argv.index("--")
    enter(Path(sys.argv[1]), [Path(word) for word in sys.argv[2:at]])
    os.execv("/usr/bin/setpriv", ["setpriv", "--bounding-set=-all", "--inh-caps=-all", "--ambient-caps=-all", "--no-new-privs", "--", *sys.argv[at + 1 :]])
