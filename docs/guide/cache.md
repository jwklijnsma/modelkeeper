# Cache of ollama.com

A project of the kind *Cache* passes models on from another registry and keeps a copy. The
installation makes one, `library`, for ollama.com's own collection:

```bash
ollama pull qwen3:8b                                        # from the internet
ollama pull 192.168.1.10:5000/library/qwen3:8b --insecure   # through modelkeeper
```

For models that someone published under their own name, `ollama pull someone/model`, add a cache
project with the setting **Namespace there** set to `someone`.

## How it behaves

- **The first pull runs at the speed of your internet connection**: parts go on to the server as
  they arrive. Servers that pull the same model at that moment share the one download.
- **A broken download continues** where it was, also after a restart.
- **Every file is checked** against its digest before it is kept. A file that does not match is
  deleted.
- **New versions.** Behind a tag like `latest` the model can change. The cache asks again after
  60 minutes, or what you set in the project.
- **No internet?** Everything that is in the cache keeps working.
- **Making room.** *Forget models not pulled for (days)* removes what nobody uses. The size limit of
  a project does not apply to a cache.

To keep a cached model for good, [give it another name](push-pull.md#give-a-model-another-name)
in one of your own projects.
