# Install with Docker Compose

[`deploy/docker-compose.yml`](https://github.com/jwklijnsma/modelkeeper/blob/main/deploy/docker-compose.yml)
runs three containers:

| Container | What it does | Port |
|---|---|---|
| `registry` | Stores and serves the models, and keeps the cache | 5000 (and 5001 inside only) |
| `panel` | The web GUI | 8080 |
| `scheduler` | Checks the servers, repeats changes the registry missed, prunes old entries | none |

All run as user 65532 with a read-only file system and without capabilities.

## Where the models go

By default they go to a Docker volume. To use a directory, for instance on a large disk or an
NFS share:

```bash
sudo install -d -o 65532 -g 65532 /srv/models
echo 'MK_MODELS_DIR=/srv/models' >> deploy/.env
```

Only one registry may use the directory. On NFS, make sure user 65532 may write to it.

## Update

```bash
docker compose -f deploy/docker-compose.yml pull
docker compose -f deploy/docker-compose.yml up -d
```

Set `MK_VERSION` in `deploy/.env` to stay on one version, for example `MK_VERSION=0.1.0`.
The GUI updates its database when it starts. Pushes and cache downloads that were running
continue or start again.

## Back up

- **The `panel` volume**: users, projects, clients and servers (`database.sqlite`), and
  `app.key`. Without that key the two-factor secrets cannot be read.
- **The models**, unless you can push or download them again. Everything is plain files.

```bash
docker run --rm -v modelkeeper_panel:/data -v "$PWD":/backup debian:bookworm-slim \
  tar -C /data -czf /backup/modelkeeper-panel.tgz .
```

Stop the containers `panel` and `scheduler` first, so the copy of the database is complete.

## Locked out?

This gives an existing user a new password, or adds an administrator:

```bash
docker compose -f deploy/docker-compose.yml exec -e MK_ADMIN_PASSWORD='a new long password' \
  panel modelkeeper-entrypoint modelkeeper:user you@example.net
```
