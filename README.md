# modelkeeper

A private registry for [Ollama](https://ollama.com) models: what Harbor is for container images,
for models. Your servers keep using the normal `ollama push` and `ollama pull`.

- **Your own models** in projects, with access per server.
- **A cache of ollama.com**: the first server downloads a model, the others get it from your network.
- **A web GUI** with every model, tag and size, and which server has which version.
- **Send a model to your servers** from the GUI, or store a model of a server in the registry.
- **Cleanup**, size limits, an audit log, two-factor or single sign-on (OpenID Connect) and Prometheus metrics.

Written in Rust. The GUI uses [Laravel for Rust](https://laravel.com/rust) (beta); the registry is a
separate program that keeps serving models when the GUI is down.

![A model in the GUI, with the servers that have it](docs/assets/tag.png)

**Documentation: <https://jwklijnsma.github.io/modelkeeper/>**

## Try it

```bash
git clone https://github.com/jwklijnsma/modelkeeper.git && cd modelkeeper
cp deploy/.env.example deploy/.env    # set the addresses, a password and a token
docker compose -f deploy/docker-compose.yml up -d
```

Then, on a machine with Ollama (192.168.1.10 is the machine above):

```bash
ollama pull 192.168.1.10:5000/library/all-minilm:22m --insecure
```

The [quick start](https://jwklijnsma.github.io/modelkeeper/getting-started/quickstart/) continues
from there. `--insecure` means plain HTTP, which Ollama requires for a registry on a private
network: [why](https://jwklijnsma.github.io/modelkeeper/reference/https/).

## Kubernetes

```bash
helm upgrade --install modelkeeper oci://ghcr.io/jwklijnsma/charts/modelkeeper \
  --namespace modelkeeper --create-namespace \
  --set panelUrl=https://modelkeeper.example.net --set admin.email=you@example.net \
  --set registry.publicUrl=http://192.168.1.10:5000
```

## Status

Early. Read [Limits](https://jwklijnsma.github.io/modelkeeper/reference/limits/) first.

## Development

```bash
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
MK_E2E_BUILD=1 tests/e2e/run.sh      # two real Ollama servers in Docker
```

MIT licensed.
