# How it works

## Why not a normal registry?

Ollama speaks almost the same protocol as container registries, but not quite. These differences
make a push or pull with a common registry fail or need workarounds:

| Ollama | What modelkeeper does |
|---|---|
| Logs in with a signature made with its Ed25519 key, not with a user name and password | Checks the signature and knows servers by their key |
| Only accepts a login page on exactly the host it is talking to | Uses the host of the request |
| Wants a `Location` header on every file download, also when the answer is the file itself | Sends one |
| Downloads the parts from that location in parallel, without its token | Signs the link for that one file |
| Wants absolute upload addresses | Builds them from the request, also behind a proxy |

## Two programs

**The registry** (`modelkeeper-registry`) stores and serves the models. It gets projects, clients and
rights from the GUI, keeps them on disk and does not need the GUI after that.

**The GUI** (`modelkeeper`) is a Laravel for Rust application with its own small database. It sends
the complete set of rights to the registry after every change. If the registry was away, the
scheduler sends it within a minute after it is back.

Laravel for Rust is still in beta. That is one of the reasons for the split: a problem in the GUI
does not stop your servers from pulling.

## On disk

```
/data/blobs/sha256/ab/<digest>            the files, each stored once
/data/partial/                            cache downloads in progress
/data/uploads/                            pushes in progress
/data/repos/<project>/<model>/tags/       which tag is which model
/data/repos/<project>/<model>/blobs/      which files the model may serve
```

Two models with the same base share its files. A file can only be read through a model that has
it, so knowing a digest is not enough to read another project's files.

## Cleanup

Deleting a tag removes the name. The files go at the next cleanup, every six hours, if no other
model uses them and they are older than 24 hours. The waiting time is there because a push first
sends the files and names them last. **Clean up now** on the overview keeps to the same 24 hours.
