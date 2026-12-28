# Long-running tasks

- About every 15 minutes during active work, and at phase changes or stalls, use elapsed time, completed work, waits and resource usage to identify what is delaying completion. Use existing signals, not polling loops.
- Check which work can run safely in parallel. Start independent work as soon as its prerequisites are met, split slow tasks or remove repeated work when that shortens the critical path. Keep shared edits and dependent checks ordered.
- At the next checkpoint, compare progress and waiting time with the previous interval. Adjust the plan if the bottleneck moved or the change did not help. Never trade away required checks, approvals, isolation or resource limits for speed.
- If an instruction itself causes avoidable delay or rework, show the user the rule and the evidence. Propose specific replacement wording, the expected benefit and the risks. Do not change or bypass the instruction without approval. Continue unaffected work.
