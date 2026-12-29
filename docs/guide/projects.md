# Projects and access

A project is the first part of a model's name and decides who may do what.

![Projects](../assets/projects.png)

| Setting | What it does |
|---|---|
| Kind | *Your own models* takes pushes. *Cache* copies from another registry, see [Cache of ollama.com](cache.md). |
| Public | Everyone who can reach the registry may pull, without a key. Pushing always needs access. |
| Fixed tags | Once pushed, a tag cannot be pointed at another model. Good for production. |
| Maximum size | A push that would go over it is refused. |

Deleting a project deletes its models from the registry. Servers that pulled them keep them.

## Clients

A client is a machine or script that uses the registry. Access is given per project: *No access*,
*Pull*, or *Pull and push*. Changes work at once.

**Ollama servers** identify themselves with the key Ollama made at its first start. There are two
ways to add one:

- Let the server try to push or pull. It is refused, and then waits under **Clients** for approval.
  Compare the fingerprint before you approve it.
- Paste its public key under **Add an Ollama server**. The key is in `~/.ollama/id_ed25519.pub` of
  the user Ollama runs as: `/usr/share/ollama/.ollama/` for the Linux service,
  `/root/.ollama/` in the container.

!!! warning "The key belongs to the server, not to a person"
    `ollama push` is carried out by the Ollama server. Everyone who can use that server's API can
    push and pull with its rights.

**Tokens** are for tools other than Ollama. A token is shown once; only a hash is stored.
