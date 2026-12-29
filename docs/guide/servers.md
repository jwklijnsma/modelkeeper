# Ollama servers

Add your servers under **Servers** with the address of their API, for example
`http://192.168.1.21:11434`. The registry must be able to reach it, so Ollama has to listen on the
network (`OLLAMA_HOST=0.0.0.0`).

!!! danger "Ollama's API has no login"
    Everyone who can reach port 11434 can use, delete and replace models. Allow only modelkeeper and
    your applications in the firewall.

![Servers](../assets/servers.png)

The GUI asks every server what it has every five minutes, and after each transfer. On the page of
a tag you then see for each server whether it has this version, another version, or none.

## Send a model to servers

Open a tag, choose the servers and **Send to these servers**. modelkeeper asks those servers to
pull, and **Transfers** shows the progress.

The servers pull from `MK_PUBLIC_URL` with their own key. So the address must work from there, and
for a project that is not public the server needs [access](projects.md#clients).

![Transfers](../assets/transfers.png)

## Store a model of a server

On the page of a server, choose a project next to a model and **Store in registry**. The server
pushes it under the same name in that project. It needs *Pull and push* there.

## Remove a model from a server

**Remove** on the page of a server deletes the model there. The registry keeps its copy.
