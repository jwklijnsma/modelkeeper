# Configuration

Everything is set with environment variables. The names used in `deploy/.env` are in the
[Compose file](../install/compose.md), the ones for Helm in the
[chart](../install/kubernetes.md).

## Registry

| Variable | Default | What |
|---|---|---|
| `MK_REGISTRY_TOKEN` | required | Shared with the GUI, at least 24 characters |
| `MK_REGISTRY_TOKEN_FILE` | | Read the token from this file instead |
| `MK_PUBLIC_URL` | | Address your servers use, see [HTTP and HTTPS](https.md) |
| `MK_LISTEN` | `0.0.0.0:5000` | What Ollama talks to |
| `MK_ADMIN_LISTEN` | `0.0.0.0:5001` | Admin API and metrics. Do not publish it. |
| `MK_DATA` | `/data` | Where the models go |
| `MK_GC_GRACE_HOURS` | `24` | Keep unused files this long |
| `MK_GC_INTERVAL_HOURS` | `6` | Time between two cleanups |
| `MK_LOG` | `info` | `error`, `warn`, `info` or `debug` |

## GUI

| Variable | Default | What |
|---|---|---|
| `APP_URL` | required | Address of the GUI. Other host names get error 400. |
| `APP_KEY` | generated in `/data/app.key` | Encrypts sessions and two-factor secrets |
| `MK_REGISTRY_URL` | `http://127.0.0.1:5001` | Admin API of the registry |
| `MK_REGISTRY_TOKEN` | required | The same value as for the registry |
| `MK_PUBLIC_URL` | `http://localhost:5000` | Address your servers use for the registry |
| `MK_REQUIRE_2FA` | `false` | Everyone must set up two-factor authentication |
| `MK_ADMIN_EMAIL`, `MK_ADMIN_PASSWORD` | | First administrator, used when there are no users yet |
| `MK_OIDC_...` | | [Single sign-on](../guide/sso.md) |
| `DB_CONNECTION` | `sqlite` | `sqlite` or `postgres` |
| `DATABASE_URL` | a file in `/data` | For PostgreSQL: `postgres://user:password@host/modelkeeper` |
| `SERVER_PORT` | `8080` | |

## Metrics

Prometheus metrics are at `/metrics` on port 5001, without a token:

| Metric | What |
|---|---|
| `modelkeeper_pulls_total` | Models pulled (manifests served) |
| `modelkeeper_pushes_total` | Models pushed |
| `modelkeeper_sent_bytes_total` | Bytes of model files sent to clients |
| `modelkeeper_received_bytes_total` | Bytes of model files received from clients |
| `modelkeeper_upstream_bytes_total` | Bytes fetched from upstream registries |
| `modelkeeper_cache_hits_total` | Requests for upstream files answered from disk |
| `modelkeeper_cache_misses_total` | Requests for upstream files that had to be fetched |
| `modelkeeper_logins_failed_total` | Refused logins |
| `modelkeeper_stored_files` | Files in the store |
| `modelkeeper_stored_bytes` | Bytes in the store, every file counted once |
| `modelkeeper_disk_total_bytes` | Size of the disk the store is on |
| `modelkeeper_disk_free_bytes` | Free space on that disk |
| `modelkeeper_uploads_running` | Pushes in progress |
| `modelkeeper_cache_downloads_running` | Upstream downloads in progress |
| `modelkeeper_jobs_running` | Ollama servers pulling or pushing on request |
