# Quick start

You need Docker with Compose on one machine, and Ollama on that machine or another one. The
examples use `192.168.1.10` for the machine that runs modelkeeper.

## 1. Start it

```bash
git clone https://github.com/jwklijnsma/modelkeeper.git && cd modelkeeper
cp deploy/.env.example deploy/.env
```

Fill in `deploy/.env`:

- `MK_PANEL_URL` and `MK_PUBLIC_URL`: the address of this machine, with ports 8080 and 5000.
- `MK_ADMIN_PASSWORD`: at least 12 characters.
- `MK_REGISTRY_TOKEN`: the output of `openssl rand -hex 32`.

```bash
docker compose -f deploy/docker-compose.yml up -d
```

Open `http://192.168.1.10:8080` and sign in.

!!! note "Error 400?"
    The GUI only answers to the host name in `MK_PANEL_URL`. Open exactly that address.

## 2. Pull through the cache

A project named `library` is there already: a cache of ollama.com, open to everyone who can
reach the registry. On a machine with Ollama:

```bash
ollama pull 192.168.1.10:5000/library/all-minilm:22m --insecure
```

The model now shows up in the GUI under **Models**. The next machine that pulls it does not
use your internet connection.

## 3. Push a model of your own

In the GUI, open **Projects**, choose **Add a project** and name it `team`. Then:

```bash
ollama cp 192.168.1.10:5000/library/all-minilm:22m 192.168.1.10:5000/team/embedder:v1
ollama push 192.168.1.10:5000/team/embedder:v1 --insecure
```

The push is refused: the registry does not know this server yet. That is on purpose. Open
**Clients**, where the server is waiting with its key.

![A server waiting for approval](../assets/approve.png)

Compare the fingerprint with the server's own (`ssh-keygen -lf ~/.ollama/id_ed25519.pub`),
choose **Approve**, give it a name and *Pull and push* on `team`. Repeat the push: it works.

## Next

[Add your Ollama servers](../guide/servers.md) to the GUI to see what is on them and to send
models to them.
