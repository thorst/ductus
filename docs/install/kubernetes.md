# Kubernetes (Helm)

The Helm chart (published with each release from 1.2 at `oci://ghcr.io/thorst/charts/ductus`;
its source is `packaging/helm/ductus`) runs the [image](docker.md) on Kubernetes: one engine,
or a [cluster](../operate/high-availability.md#a-cluster-engines-that-share-interfaces-official-build)
of engines that share your interfaces (the official build), with a Deployment for each kind of
member, a Service for each listener, readiness on `/api/v1/ready` and liveness on `/api/v1/health`.

**Use it** where everything else already runs on Kubernetes, and for a cluster: a rolling update
there replaces pods one at a time and loses nothing (measured below). **Don't** just to run one
engine on one server: the [Linux package](linux.md) keeps its ports open through an upgrade, and
one engine on Kubernetes can't (the chart's Recreate is a gap of one start; measured below).

## Before you install

- **Kubernetes 1.30 or later** (the chart's `preStop` sleep needs it) and Helm 3.8 or later.
- **PostgreSQL outside the chart**, as for every install ([PostgreSQL](postgres.md)): the
  database is the one part to protect, and its backups and failover belong to whoever runs it
  (a managed service, or an operator such as CloudNativePG). Put its URL in a Secret:

  ```sh
  kubectl create secret generic ductus-database \
    --from-literal=url='postgres://ductus:PASSWORD@db.example.internal/ductus'
  ```

- **An image with your project in it**, so a release of your interfaces is a new tag and a rolling
  update:

  ```dockerfile
  FROM ghcr.io/thorst/ductus:1.0.0
  COPY . /project
  ```

  The image is the official build from 1.2 ([which edition the files
  are](download.md#which-edition-the-files-are)), so a cluster needs nothing more in it than
  your project. Or mount the project as a volume instead (`project.volume`, below).

## Install

From the release's chart, with a `values.yaml` of your own:

```sh
helm install ductus oci://ghcr.io/thorst/charts/ductus --version 1.2.0 -f values.yaml --wait
```

**Name the version** (`--version`): the chart's version is the engine's, and the image's tag
defaults to it, so pinning the chart pins the engine. Each release's chart is also among its files
(`ductus-1.2.0.tgz`, in `SHA256SUMS`, with GitHub's attestation: `gh attestation verify
oci://ghcr.io/thorst/charts/ductus:1.2.0 -R thorst/ductus`), for a site that installs from a file
it checked, and `./packaging/helm/ductus` in a checkout at the release's tag is the same chart.

`--wait` returns once every pod is ready: started and holding its interfaces (`GET /api/v1/ready`
answers 200). One engine, one MLLP listener reachable inside the cluster:

```yaml
# values.yaml
image: { repository: registry.example.internal/our-interfaces, tag: "2026.12.1" }
env: prod
listeners:
  - { name: adt, port: 6661 }
```

A cluster of three members (the official build, with a license that includes `clustering`):

```yaml
# values.yaml
image: { repository: registry.example.internal/our-interfaces-official, tag: "2026.12.1" }
env: prod
cluster: east
members:
  - { name: engine, replicas: 3 }
listeners:
  - { name: adt, port: 6661 }
```

Then: `kubectl get pods -l app.kubernetes.io/instance=ductus` shows each pod ready, and the web UI
is one `kubectl port-forward svc/ductus-api 7700` away (the notes Helm prints after an install
say how to make the first token).

## Upgrading: a new image

```sh
helm upgrade ductus oci://ghcr.io/thorst/charts/ductus --version 1.2.0 -f values.yaml --set image.tag=2026.12.2 --wait
```

- **A cluster rolls**: Kubernetes starts one new pod, which joins the cluster beside the old
  ones and becomes ready; only then is one old pod stopped (`maxSurge: 1, maxUnavailable: 0`).
  The old pod first stops getting new connections (`preStopSeconds`, 5 s), then stops cleanly:
  its workers save what they hold and its lanes move to the other members at once, so sending
  pauses only on that pod's lanes, for one plan. A sender connected to it is disconnected and
  reconnects to another pod; a message it had no ACK for it sends again (at-least-once, and the
  engine stores it once more). Members run the old and new code side by side until the roll ends:
  [nuance](../nuances/engines.md#a-clusters-members-change-one-at-a-time-by-a-handover-level-3).
- **One engine is replaced** (Recreate): the old pod stops cleanly, then the new one starts. Senders
  are refused for that gap and send again ([nuance](../nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)).

Measured (`scripts/demo-helm.sh`: kind on one WSL machine, Kubernetes v1.37.0, a sender at 150
messages a second on one connection through a NodePort while a new image rolled out; the roll is
what one `helm upgrade --wait` took; 5 runs of the cluster, 3 of one engine (one on the release image)):

| | Pods | Roll | Messages each run | Lost | Out of order | Sender's longest wait for an ACK |
|---|---|---|---|---|---|---|
| A cluster | 2 members | 6.9–7.6 s | 3,000 | 0 | 0 | 54–163 ms (one reconnect a run) |
| One engine | 1 | 9.1–9.4 s | 3,000 | 0 | 0 | 10.7–11.0 s (3–9 reconnects) |

One engine's wait includes the sender's own 10 s timeout: a message sent on a connection to the
pod as it went away got no answer, and was sent again once the timeout passed. A sender with a
longer timeout waits longer there. In a cluster the stopping pod closes the sender's connection
as it stops cleanly, and the sender reconnects at once to a member that is ready.

**Database migrations** run as a pod starts, and every one is expand-only, so the old pods keep
working beside the new ones during a roll. A release whose notes say a migration is heavy
(`ductus upgrade --check`) is worth rolling in a quiet hour.

## Pools and roles

Each entry of `members:` is a Deployment, so a pool or a tier is an entry
([pools and roles](../operate/high-availability.md#pools-and-roles-machines-of-its-own-for-a-feed-separate-tiers)):

```yaml
# values.yaml
cluster: east
members:
  - { name: intake, role: intake, replicas: 2 }            # listen and store
  - { name: deliver, role: deliver, replicas: 3 }          # transform and send
  - { name: epic, pools: [epic], replicas: 2, nodeSelector: { tier: epic } }
listeners:
  - { name: adt, port: 6661 }                              # pool default: the intake pods
  - { name: epic-adt, port: 6670, pool: epic }             # the epic pods
```

A listener's Service sends only to ready pods that take input for its pool (role `both` or
`intake`); the chart refuses a listener no member takes input for. Each member with more than one
pod gets a PodDisruptionBudget of one, so draining a node for maintenance moves one pod's lanes at
a time.

## Settings

The chart refuses a setting it doesn't know (its `values.schema.json`): a typo is said at
install (`additional properties 'replica' not allowed`), never ignored. Set lists such as
`members` and `listeners` in a values file: `--set members[0].replicas=3` replaces the whole list
with an entry that has only `replicas` (Helm's rule), which the chart then refuses.

| Setting | Default | What |
|---|---|---|
| `image.repository`, `image.tag` | `ghcr.io/thorst/ductus`, the chart's version | The image, with your project in it |
| `image.pullPolicy`, `imagePullSecrets` | `IfNotPresent`, none | As for any pod |
| `env` | `dev` | `DUCTUS_ENV`: the project's `environments/<env>.yaml`. `prod` needs a license for paid features |
| `database.existingSecret`, `database.key` | `ductus-database`, `url` | The Secret holding the database URL (`DUCTUS_DATABASE_URL`) |
| `secretKey.existingSecret`, `secretKey.key` | none, `key` | `DUCTUS_SECRET_KEY`, which encrypts stored secrets ([environments](../configure/environments.md)) |
| `cluster` | none: one engine | The cluster's name (`DUCTUS_CLUSTER`, the official build). Without it, one member of one pod, replaced by Recreate |
| `members[]` | one, `engine` | Each a Deployment: `name`, `replicas`, `pools` (`DUCTUS_POOL`), `role` (`both`, `intake`, `deliver`), `resources`, `nodeSelector`, `tolerations`, `affinity` |
| `listeners[]` | none | Each a Service: `name`, `port` (the interface's), `pool` (default `default`), `protocol`, `nodePort` |
| `service.type`, `.annotations`, `.externalTrafficPolicy` | `ClusterIP` | The listeners' Services. `Local` keeps a sender's own address (for an interface's `allow:`) |
| `api.service.type`, `.port`, `.nodePort` | `ClusterIP`, 7700 | The API and web UI; put an Ingress with TLS in front |
| `stopTimeoutSeconds` | 30 | `DUCTUS_STOP_TIMEOUT`; the pod gets this plus `preStopSeconds` plus 15 s before a kill |
| `preStopSeconds` | 5 | How long a stopping pod keeps listening while Kubernetes stops sending it connections |
| `project.volume` | none: the image's `/project` | A volume mounted read-only at `/project` instead |
| `extraEnv`, `extraVolumes`, `extraVolumeMounts` | none | Your environment's variables, certificates |
| `podAnnotations`, `podLabels`, `serviceAccountName` | none | As for any pod |
| `podSecurityContext`, `securityContext` | user 10001, read-only root, no capabilities | The engine writes only to `/tmp` (an emptyDir) |

**The probes:** a startup probe on `/api/v1/health` gives a start up to 5 minutes before liveness
counts; readiness is `/api/v1/ready` every 2 s (a pod that's stopping, draining or cut off from the
database leaves its Services within 4 s); liveness is `/api/v1/health` every 10 s, a pod restarted after a
minute without an answer.

## Not yet

- **A chart repository**: install from a checkout of the repository at the release's tag. A
  published chart (an OCI artifact beside the image) comes with the first site that asks.
- **An official-build image**: build one from the public image and the official binary (above).
