# Install on Kubernetes

```bash
helm upgrade --install modelkeeper oci://ghcr.io/jwklijnsma/charts/modelkeeper \
  --namespace modelkeeper --create-namespace \
  --values values.yaml
```

A `values.yaml` to start from:

```yaml
panelUrl: https://modelkeeper.example.net
admin:
  email: you@example.net

registry:
  publicUrl: http://192.168.1.10:5000   # what your Ollama servers use
  persistence:
    size: 1Ti
  service:
    type: LoadBalancer
    loadBalancerIP: 192.168.1.10

panel:
  ingress:
    enabled: true
    host: modelkeeper.example.net
    annotations:
      cert-manager.io/cluster-issuer: letsencrypt
```

The notes after the installation show how to read the generated password. All values, with
explanations, are in
[`values.yaml`](https://github.com/jwklijnsma/modelkeeper/blob/main/charts/modelkeeper/values.yaml).

## Good to know

- **The registry gets its own address**, not an ingress, because Ollama does not download over
  HTTPS from a private address. See [HTTP and HTTPS](../reference/https.md). With a public
  address, use `registry.ingress` instead. Allow large requests there: Ollama pushes in parts of
  up to 1 GB. For ingress-nginx:

    ```yaml
    registry:
      publicUrl: https://models.example.net
      service: { type: ClusterIP }
      ingress:
        enabled: true
        host: models.example.net
        annotations:
          nginx.ingress.kubernetes.io/proxy-body-size: "0"
          nginx.ingress.kubernetes.io/proxy-request-buffering: "off"
          nginx.ingress.kubernetes.io/proxy-buffering: "off"
          nginx.ingress.kubernetes.io/proxy-read-timeout: "3600"
    ```

- **One registry pod.** Pushes and cache downloads live in one process, so the deployment has one
  replica and is replaced, not rolled.
- **Volumes and secrets survive `helm uninstall`.** Delete them yourself when you are done:
  `kubectl -n modelkeeper delete pvc,secret -l app.kubernetes.io/instance=modelkeeper`.
- **PostgreSQL** instead of SQLite for the GUI: set `panel.database.type: postgres` and
  `panel.database.url`.
- **The network policy** lets only the GUI and the namespace `monitoring` reach the admin API on
  port 5001. Change the namespace with `networkPolicy.monitoringNamespace`.
- **Prometheus**: `metrics.serviceMonitor.enabled: true`.
- **OpenShift**: the pods ask for user 65532, which the default `restricted-v2` policy refuses.
  Give the service account the `nonroot-v2` SCC.
- **Argo CD** renders the chart without access to the cluster, so it would generate new secrets on
  every sync. Create the Secret yourself and set `existingSecret`.
