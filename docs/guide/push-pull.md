# Push and pull

A model in modelkeeper is called `<address>/<project>/<model>:<tag>`. The GUI shows the exact
commands for every model.

```bash
# pull and run
ollama pull 192.168.1.10:5000/team/assistant:v1 --insecure
ollama run 192.168.1.10:5000/team/assistant:v1

# push something you made or fine-tuned
ollama create 192.168.1.10:5000/team/assistant:v2 -f Modelfile
ollama push 192.168.1.10:5000/team/assistant:v2 --insecure
```

`--insecure` means plain HTTP. When you need it: [HTTP and HTTPS](../reference/https.md).

To use the short name in your applications, copy it after pulling. This takes no extra space:

```bash
ollama cp 192.168.1.10:5000/team/assistant:v2 assistant
```

## Names

Project, model and tag may have letters, digits, dots, dashes and underscores. There is always
exactly one project: `team/chat/assistant` does not work.

## Give a model another name

On the page of a tag, **Give it another name** points a second name at the same files: from a
test project to production, or to keep a cached model in one of your own projects. It takes no
extra space.

## Other tools

`oras`, `skopeo` and scripts can use the registry too, with a token. Add one under
**Clients > Add a token**:

```bash
echo "$TOKEN" | oras login 192.168.1.10:5000 --username ci --password-stdin --plain-http
oras manifest fetch 192.168.1.10:5000/team/assistant:v1 --plain-http
```
