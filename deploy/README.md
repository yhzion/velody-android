# First release with the queue and the Rust servers

Run the new rollout script from a detached checkout. The installed script predates both: it would look for the queue among the server programs and give the release up before it moves anything.

```bash
cd ~/yhzion/velody-android && git fetch origin main --tags && d=$(mktemp -d) && git worktree add --detach "$d/roll" origin/main && python3 "$d/roll/deploy/roll.py" --to origin/main; git worktree remove --force "$d/roll"
```

# The two servers

`velody-gateway` and `velody-stage` are Rust programs, started through `tools/native/run.sh`. The rollout builds them before it moves or restarts anything, then puts in the new unit files (drop-ins stay as they are) and restarts the servers. When one does not come back, the checkout and the unit files return to the version before and the old servers are restarted and checked.

`run.sh` starts only what was built for the sources in the checkout. After a `git pull` by hand, run `tools/native/build.sh` before the next restart, or the servers do not start.

A roll also makes the installed `velody-stage.service` and `velody-gateway.service` the release's own: a hand edit of these two files is overwritten, so keep local changes in drop-ins. After a roll that was cut off (power loss, kill) or a `git pull` by hand, roll the same release again: it replaces the units that differ and restarts those servers. A way back that was cut off is finished with `--to` the commit the checkout has (`git rev-parse main`): the roll stays on it, even while a server still runs a newer release, and restarts both.

The Rust gateway runs no Haru conversation server: with `VELODY_HARU_WS` set it refuses to start, so the rollout fails its health check and goes back to Python. Unset it before the roll.

# Going back to the Python servers

Right after the roll, while `main` is still where it left it, this returns the checkout and the unit files to the version before:

```bash
python3 ~/yhzion/velody-android/deploy/roll.py --back
```

`--back` goes one release only. On a later release, keep the checkout and override what the two units start with a drop-in; the rollout leaves drop-ins alone:

```bash
for server in gateway:voice_gateway.py stage:stage/director.py; do
  d=~/.config/systemd/user/velody-${server%%:*}.service.d; mkdir -p "$d"
  printf '[Service]\nExecStart=\nExecStart=/usr/bin/python3 %%h/yhzion/velody-android/backend/%s\n' "${server#*:}" > "$d/50-python.conf"
done
systemctl --user daemon-reload && systemctl --user restart velody-stage velody-gateway && sleep 10 && curl -fsS http://127.0.0.1:8121/health && curl -fsS -o /dev/null http://127.0.0.1:8122/
```

The Python servers have what was ported, not what was changed only in Rust since. To return to Rust, remove the two drop-ins:

```bash
rm ~/.config/systemd/user/velody-{gateway,stage}.service.d/50-python.conf && systemctl --user daemon-reload && systemctl --user restart velody-stage velody-gateway
```
