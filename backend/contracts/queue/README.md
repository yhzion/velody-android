# queue

The job queue (`backend/queue/`) is an HTTP service on `127.0.0.1:8123` beside the voice gateway. The gateway hands it orders, follows its jobs and answers its questions; nobody else calls it. Its contract is one document per exchange, as the bridge's (`../bridge/README.md`): the `request` and the `response` of the same call in one `$def`. The words are `docs/job-queue.md` 9.1 to 9.4.

## The line

- Who may call: a program of the same user that holds the shared token, on loopback. Every call carries `X-Velody-Time`, `X-Velody-Nonce` (32 hex) and `Authorization: Velody-Queue <hex>` over method, path with query, time, nonce and body hash; the key is HMAC-SHA-256 of the trimmed token under `velody-queue-key-v1` (`backend/queue/src/auth.rs:14` (`derive_key`)). Every answer after an accepted signature carries `X-Velody-Proof` (`backend/queue/src/server.rs:109-111` (`handle`)), 403 `bad_host` and `bad_origin` among them: both are judged only once the signature has been accepted. An answer refused before the signature — no credentials, 413, 408 `body_timeout` and 400 `bad_request`, whose body is waited for first (`backend/queue/src/http/limits.rs:39` (`body`)) — carries none. The service binds `127.0.0.1:8123` (`backend/queue/src/config.rs:11` (`DEFAULT_PORT`), `backend/queue/src/main.rs:110`).
- Order: one request, one answer. The stream (`GET /v1/news`, 9.4) keeps answering: `data:` frames in order, a `: beat` every 3 s, `: bye` last where it can be written. Every mutating call and every stream is refused 503 `snapshot_required` before this service start's first committed snapshot handshake (9.4).
- When it breaks: a dropped call may be repeated; every operation is safe to repeat (9.3). A caller that loses the line comes back by the handshake and streams from its `latest_seq` (9.4). The gateway lags (`lines.json`: `older: gateway`): a field the queue begins to send must not confuse an older gateway.

## The messages

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `get-health-200`, `get-health-503` | exchange | `backend/queue/src/http/mod.rs:209` | the gateway |
| `get-jobs-200` | exchange | `backend/queue/src/http/snapshot.rs` | the gateway at every start and reconnect |
| `get-job-200` | exchange | `backend/queue/src/store/reads.rs` (`inspect`) | the gateway following a job |
| `post-jobs-201`, `post-jobs-200` | exchange | `backend/queue/src/store/admission.rs` (`admit`) | the gateway handing an order in |
| `post-cancel-200`, `post-retry-201`, `post-retry-200` | exchange | `backend/queue/src/http/job.rs` | the gateway |
| `post-approve-200`, `post-decline-200`, `post-resolve-200`, `post-told-200` | exchange | `backend/queue/src/store/rules.rs` | the gateway answering a question of the job |
| `get-news-200`, `get-news-410` | exchange | `backend/queue/src/http/news.rs` (`get`) | the gateway following the news |
| `error-400` … `error-503` | exchange | `backend/queue/src/http/mod.rs` (`Failure`) | the gateway |

## Examples

Examples are named for their `$def`; each `$def` has a valid example and a refused one that differs in one JSON path. The bodies are made up. `request.headers` holds what the contract names (`Idempotency-Key` where the operation takes it); the signature headers are the caller's business (9.1) and stand in no `$def`. `get-news-200` shows a stream body as one line: a `data: ` frame, `: beat` or `: bye`; the frames themselves are what a conversation plays (`../play/conversations/queue/`).
