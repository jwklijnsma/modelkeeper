# Security

## Who can do what

- **Servers sign in with a key.** Ollama signs its login with its Ed25519 key. The registry checks
  the signature, the address it was made for and the time (at most five minutes off), and gives out
  a token for one hour. The token only says who the server is: rights are looked up on every
  request, so taking them away works at once.
- **Unknown servers** can pull from public projects and nothing else.
- **People** sign in to the GUI with a password of at least 12 characters and, if you want, a
  second factor. Five attempts per minute are allowed.
- **With [single sign-on](guide/sso.md)** the provider checks the password and the second factor. The
  registry of who may do what stays here, or follows the groups at the provider.
- **The admin API** (port 5001) accepts only `MK_REGISTRY_TOKEN`. Do not publish that port. The
  Compose file does not, and the Helm chart puts a network policy in front of it.

## Know these before you rely on it

!!! warning "On a private network the traffic is not encrypted"
    Ollama refuses to download over HTTPS from a private address, so there the registry is used
    over HTTP ([why](reference/https.md)). Someone who can listen in on that network can read the
    models and use a token until it expires. Keep the registry on a network you trust, or reach it
    through a VPN.

- **Download links.** Ollama fetches the parts of a file without its token. The registry therefore
  gives it a link that is signed for that one file and works for 12 hours. Whoever has the link can
  download that file, also after the server lost its access.
- **Ollama's own API has no login.** Everyone who can reach port 11434 of a server can push and pull
  with that server's key.
- **Models are not scanned.** The registry checks that a file is what it says it is, not whether it
  is a model you should trust.
- **Operators can make the registry connect to an address they choose** (servers and cache sources).
  Give that role to people who may know what is on your network.

## The containers

Both images run as user 65532 with a read-only file system and no capabilities. Images on
`ghcr.io` are signed with cosign and come with an SBOM. To verify one:

```bash
cosign verify ghcr.io/jwklijnsma/modelkeeper:latest \
  --certificate-identity-regexp '^https://github.com/jwklijnsma/modelkeeper/' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

## Report a problem

Please use a [private security advisory](https://github.com/jwklijnsma/modelkeeper/security/advisories/new),
not a public issue.
