# modelkeeper

A private registry for [Ollama](https://ollama.com) models: what Harbor is for container
images, for models. Your servers keep using the normal `ollama push` and `ollama pull`.

- **Your own models** in projects, with access per server: who may pull, who may push.
- **A cache of ollama.com.** The first server downloads a model from the internet, the
  others get it from your network.
- **A web GUI** with every model, tag and size, and which of your servers has which version.
- **Send a model to your servers** from the GUI, or store a model of a server in the registry.
- **Cleanup** of files no model uses any more, size limits per project, an audit log,
  two-factor or [single sign-on](guide/sso.md) (OpenID Connect) and Prometheus metrics.

Written in Rust: the GUI with [Laravel for Rust](https://laravel.com/rust), the registry as a
separate program that keeps serving models when the GUI is down.

![A model in the GUI, with the servers that have it](assets/tag.png)

## How the parts fit

```mermaid
flowchart LR
  gpu1[Ollama<br>gpu-1] -- "push, pull" --> registry[Registry<br>:5000]
  gpu2[Ollama<br>gpu-2] -- pull --> registry
  registry -- "first pull only" --> hub[(ollama.com)]
  registry --- disk[(Models on disk)]
  you([You]) --> panel[Web GUI<br>:8080]
  panel -- "admin API :5001" --> registry
  registry -. "asks a server to<br>pull or push" .-> gpu2
```

## Where to start

| You want to | Read |
|---|---|
| See it work on one machine | [Quick start](getting-started/quickstart.md) |
| Install it to stay | [Docker Compose](install/compose.md) or [Kubernetes](install/kubernetes.md) |
| Download models once for all servers | [Cache of ollama.com](guide/cache.md) |
| Know why the commands have `--insecure` | [HTTP and HTTPS](reference/https.md) |
| Know what it does not do | [Limits](reference/limits.md) |
