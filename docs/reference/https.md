# HTTP and HTTPS

**On a private network: use `http://` and `--insecure`. On a public address: use `https://`
without it.**

This is how Ollama works, not a choice of modelkeeper:

- Ollama refuses to download model files over HTTPS from a private address such as `192.168.x.x`
  or `10.x.x.x`, also when a DNS name points there and the certificate is valid.
- `--insecure` lifts that, but also makes Ollama use plain HTTP.

| Registry is at | `MK_PUBLIC_URL` | Command |
|---|---|---|
| Private address, or a name that points to one | `http://192.168.1.10:5000` | `ollama pull ... --insecure` |
| Public address | `https://models.example.net` | `ollama pull ...` |

The GUI shows the right command for the address you set, and uses the same rule when it sends
models to servers.

What HTTP means for the security of your setup: [Security](../security.md).

## Behind a proxy

With HTTPS a proxy in front of the registry handles the certificate. It has to:

- pass on `Host` and `X-Forwarded-Proto`;
- allow request bodies of any size, and not buffer them;
- allow long requests: at least an hour.

The GUI (port 8080) can be behind HTTPS on any network. It only needs `Host`,
`X-Forwarded-Proto` and `X-Forwarded-For`, and the right address in `APP_URL`.
