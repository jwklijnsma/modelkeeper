# Limits

What this version does not do. Plan around these.

## Not there yet

- **An API** for automating the GUI. One command [adds servers](../guide/servers.md#from-a-script).
- **Signing out everywhere.** Signing out here does not sign you out at the single sign-on provider.
- **Copies between two registries**, and more than one registry on the same storage.
- **S3 storage.** Models are files on a disk or NFS share.
- **Schedules**, such as "keep these servers on the newest `team/assistant`". Sending a model is
  something you do.
- **Scanning or signing of models.**

## Because of Ollama

- **No HTTPS on a private network.** See [HTTP and HTTPS](https.md).
- **Models that are stored per tensor** (used by Ollama's MLX engine) are sent twice to the server on
  a pull, because Ollama asks for each file twice. They are stored once.
- **Names have exactly one project** and one model name.
- **A server's rights are those of its key**, not of the person using it.

## Laravel for Rust is in beta

The GUI is built on version 0.7. Its interface can still change, so updating it can take work. The
registry does not use it.

## Tested with

The end-to-end test runs the current Ollama image with SQLite, on `amd64`. The `arm64` images are
built the same way but are not tested on such a machine, and neither is PostgreSQL.
