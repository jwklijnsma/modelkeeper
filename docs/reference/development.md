# Development and tests

```bash
git clone https://github.com/jwklijnsma/modelkeeper.git && cd modelkeeper
cp .env.example .env                      # set MK_REGISTRY_TOKEN
cargo run -- key:generate
cargo run -- migrate && cargo run -- modelkeeper:install
MK_ADMIN_PASSWORD='a long password' cargo run -- modelkeeper:user you@example.net

# in one terminal, with the same token as in .env
MK_REGISTRY_TOKEN=... MK_DATA=./storage/models cargo run -p modelkeeper-registry
# in another one
cargo run                                 # http://localhost:8000
```

You need Rust 1.99 or newer.

| Where | What |
|---|---|
| `src/` | The GUI: `routes/web.rs`, `http/handlers/`, `models/`, `services/`, `console/` |
| `resources/views/`, `public/` | Templates, CSS and JavaScript. There is no build step. |
| `registry/src/` | The registry: `registry.rs` (what Ollama talks to), `cache.rs`, `store.rs`, `admin.rs` |
| `charts/`, `deploy/` | Helm chart and Compose file |

## Tests

```bash
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# the registry from the outside, with a client that behaves like Ollama
pip install cryptography
cargo build -p modelkeeper-registry && python3 registry/tests/test_registry.py

# single sign-on, with a small OpenID Connect provider
cargo build && python3 tests/test_sso.py

# everything in containers, with two real Ollama servers
MK_E2E_BUILD=1 tests/e2e/run.sh
tests/e2e/run.sh down
```

## Releases

Every change is a pull request. Merging one makes a release: the label `release:minor` or `release:major` raises
that part of the version, otherwise the patch number goes up.
