# First release with the queue

Run the new rollout script from a detached checkout. The installed script predates the queue and would look for it in the bridge's build folder.

```bash
cd ~/yhzion/velody-android && git fetch origin main --tags && d=$(mktemp -d) && git worktree add --detach "$d/roll" origin/main && python3 "$d/roll/deploy/roll.py" --to origin/main; git worktree remove --force "$d/roll"
```
