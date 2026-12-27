# queue-worker

The queue hands each attempt to its worker in files, and the worker hands its records back in files: no line of network lies between them, only the folders of one attempt (`docs/job-queue.md` 4.1, 4.2). So this line's kind is `files`: a direction's `$defs` are the contents of files, without a `type` (lines.json). The queue writes `order.json` into the attempt folder (`backend/queue/src/launch.rs:166` (`prepare`)); the worker writes its records beside it, and the queue reads them when the attempt is over (`backend/queue/src/settle.rs:348` (`read_records`)). One record the worker program does not write: `exit.json` comes from the queue's own helper in `ExecStopPost`, which spells the exit fields of the systemd invocation (`backend/queue/src/helpers.rs:114` (`exit_record`)). The worker lags (`lines.json`: `older: worker`), because a worker may be an older build than the queue that started it.

## The files

| File | Direction | Written by | Read by |
|---|---|---|---|
| `order.json` | order | `backend/queue/src/launch.rs` (`prepare`) | the worker program of the kind (4.1) |
| `result.json` | records | the worker program | `backend/queue/src/settle.rs` (`read_records`) |
| `result.json` of a strict job (`result-strict`) | records | the worker program | `backend/queue/src/settle.rs` (`read_records`) |
| `proposal.json` | records | the worker program | `backend/queue/src/settle.rs` (`read_records`) |
| `receipt.json` | records | the worker program | `backend/queue/src/settle.rs` (`read_records`) |
| `failure.json` | records | the worker program | `backend/queue/src/settle.rs` (`read_records`) |
| `exit.json` | records | the queue's helper in `ExecStopPost`: `backend/queue/src/helpers.rs` (`exit_record`) | `backend/queue/src/settle.rs` (`read_records`) |

## What the tools check of a file

The kind has no `binary` and no refusal by name: each `$def` is the whole content of one file, so a `-valid` example is one file's content and a `-invalid` one differs from it in one JSON path, as every kind's examples do. What the tools cannot check: which file of a direction stands in which folder, and that an attempt that writes `receipt.json` also settles — the events machine decides that (docs/job-queue.md 4.2, 7).

## Where the ends differ today

- `order.effect` (`n`, `key`, `payload_hash`, `payload_path`) is optional: an order carries it only when the attempt settles an effect (7).
- `result` and `result-strict` are two `$defs` of one file name: a strict job's worker writes `{"location": …}` instead of the episode it made (8.1), and the queue reads the one or the other by the job's `strict`.
- `exit` names `result`, `code` and `status`; a `failure.json` names only `code` (8.2).
