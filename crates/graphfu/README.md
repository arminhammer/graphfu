# graphfu

Lays out compound graphs with `graphfu-engine` — reading D2, Mermaid, Kubernetes manifests, Helm
charts, CloudFormation templates, and CDK stacks. The crate has two front ends:

- **Native CLI** (`graphfu layout`): turns any supported input into SVG, PNG/APNG, or geometry JSON.
  The same binary also draws icons (`graphfu icon`), diffs graphs (`graphfu diff`), and runs the
  evaluation tools (`corpus`, `analyze`, `benchmark`, …).
- **WebAssembly module**: the same layout, imported from JavaScript or TypeScript.

Both call the same library functions in `src/lib.rs`: `layout_svg` and `layout_geometry`.

## CLI

```sh
cargo run -- layout diagram.d2 -o diagram.svg --strategy layered
cargo run -- layout diagram.d2 --format json   # geometry JSON

# Input defaults to stdin and output to stdout:
printf 'a -> b\nb -> c\n' | graphfu layout > diagram.svg
```

## Kubernetes manifests and Helm charts

Besides D2, `layout` reads Kubernetes manifests (multi-document YAML) and Helm charts. A chart
is rendered with `helm template` (CRDs and hooks included), using the chart's default values
unless values are given, and then drawn like manifests: nothing is translated to D2.

```sh
# A chart directory or .tgz is detected; values files and --set work as in Helm.
cargo run -- layout fixtures/argo-helm/charts/argo-cd --release argocd -n argocd \
  -f my-values.yaml --set server.replicas=2 --group-by component -o argo-cd.svg
# Manifests from anywhere (kustomize, kubectl, a CI artifact):
kubectl kustomize overlays/prod | cargo run -- layout --input-format kubernetes > prod.svg
```

Every resource is drawn. Workloads are containers holding their pod, which holds its
containers and pod-local volumes (`emptyDir`, claim templates, …). Config maps, secrets and
claims point at the containers that mount them, labeled with the mount path, or read them
(`env`, dashed). Services point at the containers their target ports reach; service accounts at
the workloads that run as them; roles at the subjects bound to them (a binding is an
edge, labeled with the binding's name); network policies,
budgets and autoscalers at the workloads they select or scale. Things referenced but not
created by the chart (a secret made by a hook, an optional TLS secret) are dashed nodes.
Each namespace is grouped by `app.kubernetes.io/component` (`--group-by namespace` turns that
off); config maps, secrets, claims, service accounts and cluster roles go with the component
that uses them, or into `shared` when several do. Components are packed in a grid with
`shared` in the middle. Network policies sit between the pods they let traffic in
from and the pods they guard; peers outside the release (other namespaces, address blocks,
anywhere) and users and groups bound to roles are dashed nodes in an `outside the release`
group. In the isometric and plan views each workload is a chassis carrying its pod's contents:
containers are thin plates with their mounts as low tiles on them, beside the pod's volumes.

From JavaScript, pass `{ input: "kubernetes", kubernetes: { namespace, grouping } }`.

## CloudFormation templates and CDK stacks

`layout` also reads CloudFormation templates (JSON, or YAML with the short `!Ref`/`!GetAtt`/`!Sub`
tags), and a directory of them: a CDK `cdk.out` (from `cdk synth`) or any directory of
`*.template.json` files. Nested stacks are read from beside their parent.

```sh
cargo run -- layout template.yaml -o stack.svg
cargo run -- layout cdk.out --projection isometric -o stacks.svg
cargo run -- layout cdk.out --stack-group-by stack     # no per-construct containers
```

Every resource is drawn once, or folded into what it stands for. Each stack is a container.
**Layering** follows the network and what belongs together: a VPC is a container in its stack and
its subnets are containers in the VPC; a resource that runs in one subnet (a NAT gateway, an
instance) stands in it, and one that spans several (a load balancer, a fleet, a function in a VPC)
stands in the VPC. Templates synthesized by the CDK carry construct paths: every construct that
made several resources is a container (`--stack-group-by stack` turns that off). A resource that
others belong to is a container holding them: a REST API with its methods, stage and authorizer, a
load balancer with its listeners, an ECS cluster with its services. **Shelving** works as for
Kubernetes: an ECS service is a set holding its task, which holds its containers, so in the
isometric view the service is a chassis the task's containers stand on (an EC2 instance elsewhere
in the diagram does not change that; only hosts of the same platform make sets levels).

Route tables, associations and routes become edges from subnets to the gateways they reach (labeled
with the destination block); security group rules become edges between groups, and from the
Internet when a rule lets `0.0.0.0/0` in (labeled `tcp 80`); IAM policies become edges from the role
to what it may use (`read`, `write`, `read/write`, `admin`); Lambda permissions, event source
mappings, subscriptions and rule targets become edges along the flow of events. Any other
`Ref`/`Fn::GetAtt`/`Fn::Sub` between resources is an edge from the resource that uses to the one
used, labeled with the property (`env TABLE`, `layer`, `log group`). `DependsOn` is ordering, not
architecture, and is not drawn. Imports without an exporter in the given stacks are dashed nodes.
Icons are the AWS architecture icons; resources AWS has no service icon for (security groups,
roles, gateways, custom resources) are drawn as what they do.

From JavaScript, pass `{ input: "cloudformation", cloudformation: { grouping } }`; several
templates are separated by `--- <stack name>` lines.

The tests draw the templates `cdk synth` writes for the TypeScript apps of
[aws-samples/aws-cdk-examples](https://github.com/aws-samples/aws-cdk-examples)
(`fixtures/cloudformation`, regenerate with `mise run cfn-fixtures`).

## Diffs

`graphfu diff OLD NEW` draws what changed between two versions of anything `layout` reads,
with the same options:

```sh
git worktree add ../base main
graphfu diff ../base/charts/app charts/app -f my-values.yaml -o diff.svg
graphfu diff old.yaml new.yaml --projection isometric -o diff-iso.svg
graphfu diff old.d2 new.d2 --show before -o before.svg   # or `after`
graphfu diff old.yaml new.yaml --show animation -o diff.svg
graphfu diff old.yaml new.yaml --show animation --format apng -o diff.png
```

`--show animation` plays the change on a 7 s loop: the old version, then what was removed fades
out, then what was added fades in. The SVG animates with CSS, so it also plays inside an `<img>`;
viewers asking for reduced motion see the still diff. `--format apng` records the same loop.
Changed and moved things keep their marks throughout.

Added is green (`+`), removed red and dashed (`−`), changed amber (`~`) and moved purple
(`→`); the rest is faded. A list of the changes, with the fields that differ, goes to stderr,
and `--format json` writes them with the geometry. From JavaScript,
`layoutDiff(before, after, options, view)` returns `{ svg, changes }`.

**Nothing moves between views.** Both versions are merged into one graph (what was removed is
put back where it was) and laid out once; every view draws that one layout, so
they can be flipped between or overlaid. A later diff is a new layout.

Things are matched by identity, not by where they are drawn: D2 and Mermaid IDs; a Kubernetes
object's kind, namespace and name; a CloudFormation resource's stack and logical ID. So a
Deployment given another `app.kubernetes.io/component` has moved, while a renamed one is one
removed and one added. Chart version, app version and `checksum/*` labels and annotations are
ignored. Values a chart generates at random on every render show as changed.

## Isometric view

`--projection isometric` draws the layout as a 30° isometric floor plan. Nodes become blocks
standing on square footprints, containers become zones on the floor with a title ribbon along
their front edge, and edges run along the floor with a direction badge at their midpoint.

### Generated icons

Nodes whose `icon:` names a *kind* get an icon generated on the fly (by
`graphfu-iso`), with no icon pack:

| Key | Drawn as |
|---|---|
| `aws/<service>`, `cncf/<project>` | the service's artwork on a compute module; load balancers on a round appliance, S3 on a bucket, EBS/EFS/`FSx` on a disk stack |
| `k8s/pod`, `k8s/deployment`, `k8s/statefulset`, … | a Kubernetes-blue module (pods stand at ¾ size) |
| `k8s/node`, `ecs/instance` | a host chassis |
| `k8s/svc`, `k8s/ingress`, `k8s/configmap`, `k8s/secret`, `k8s/pv`, `k8s/pvc` | Kubernetes resource shapes |
| `ecs/task` | a cargo container |
| `catalog/<shape>` | a built-in shape, e.g. `catalog/server/server-cube`, `catalog/cloud/aws_front` |
| `container/<shape>` | a container shape, e.g. `container/software-package` |

Each node is sized from its icon's footprint, so a pod is smaller than a server and a host spans
a whole shelf. Every generated icon is embedded once as a `<symbol>`, and the top-down view
(`--projection plan`) draws its matching plan drawing, from the same layout:

```sh
cargo run -- layout crates/graphfu/examples/aws-isometric.d2 \
  --projection isometric -o aws.svg
cargo run -- layout crates/graphfu/examples/aws-isometric.d2 \
  --projection plan -o aws-plan.svg
```

Before layout, the diagram's context decides how hosts and sets are layered
([k8s-isometric.d2](examples/k8s-isometric.d2)):

- **What the shelf is depends on context.** With hosts in the diagram, hosts are the shelves
  (below). Without any (a Helm chart, a list of manifests), each set (`k8s/deployment`,
  `k8s/statefulset`, `k8s/job`, …) is the shelf. A set of pods is one block with the pods on
  it. A set holding a pod that lists what runs in it (a Helm workload: containers, volumes,
  volume mounts) is drawn as a chassis with the pod's contents standing on it, laid out and
  wired as in the flat view; edges to the pod itself end at the set.
- **Block**: a host container (`k8s/node`, `ecs/instance`, `aws/ec2`) that holds only pods
  becomes one chassis with its workloads (pods, tasks) standing on its shelves, and its name
  on the chassis in both views instead of a floor label. Other leaves
  inside it (services, config maps, volumes) move out next to it, keeping their IDs and edges.
  A host with nothing on it is an empty chassis with its name on it.
- **Level**: a host that holds a set (a deployment, a daemon set, …), and every set
  (`k8s/deployment`, `k8s/cronjob`, …), is a nested level: its children are laid out inside
  it, and it is drawn as a plate under them, sized to fit. Everything on a level stays where
  you put it. A host level is dressed as its machine's chassis (light top, dark front with the
  platform badge and the host's name), and a set is a plate with one color on every node (by
  set name). A set's pods are laid out in a near-square grid.
- A daemon set (`k8s/daemonset`) beside hosts puts a one-pod copy of itself on every host, so
  those hosts become levels. Edges to it become one edge per copy (`<id>#1`, `<id>#2`, …).
- Only things connected to as a whole become blocks: a host with an edge to one of its pods is
  a level instead, so the edge reaches that pod.
- A plate is any container with `style.elevation` (its thickness in px): in the isometric view
  its sides hang below its top, so its children stand on it without being lifted. An edge
  that crosses a plate's front or right edge runs down (or up) its side.
- Arrow badges on edges sit on the bend nearest the edge's middle, pointing along the segment
  that leaves it (straight edges keep them at their midpoint).
- Edges end on a block's base, never in the empty floor reserved behind it.
- Every pod on a block keeps a `<g data-node-id="…" data-member-of="…">` hover target with its
  label as a tooltip.
- Tall blocks reserve some empty floor behind them, so their neighbours stay visible.
- In the top-down view, every catalog shape is drawn as seen from above (its top faces and
  the artwork on them; clouds and config boxes as their outline and mark), not a plain tile.

Add or override kinds with `--kinds kinds.json` (`iso.kinds` in wasm), by key:

```json
{
  "my/worker": { "like": "k8s/pod", "color": "grape" },
  "nomad/client": { "role": "host", "shape": "host", "platform": "nomad" },
  "db/aurora": { "role": "storage", "artwork": "aws/aurora", "shape": "disk-stack" }
}
```

`like` starts from an existing kind; `role` is `host`, `workload`, `replica-group`, `resource`,
`network`, `storage`, `plain` or `zone`; `shape` is `compute`, `network`, `bucket` or
`disk-stack` (with `artwork`), a container shape, a catalog shape, `host` or `none`; `color`
is `#rrggbb` or a palette name; `size` scales the footprint; `everyHost` copies a replica
group onto every host beside it.

Other keys go to the icon pack. `--no-generated-icons` (`iso.generatedIcons: false` in wasm)
turns generation off. The `aws/*` and `cncf/*` artwork adds about 2.4 MB to the wasm module;
build with `--no-default-features` to leave it out (Kubernetes kinds and catalog shapes still
work).

### Icon packs

The icon pack is a git submodule (see `assets/isometric/README.md`):

```sh
git submodule update --init
cargo run -- layout crates/graphfu/examples/argo-icon-pack.d2 \
  --projection isometric \
  --icon-pack assets/isometric/cloud-native-isometric-icons -o argo.svg
```

Without an icon pack every node is drawn as a shaded prism (cylinders, circles and ovals are
round; diamonds and hexagons keep their outline) with its label on the top face. With a pack,
D2 `icon:` values are looked up in it, either by full key (`kubernetes/resources/svc`, the path
below `svg/` without the extension) or by the shortest key ending in that name
(`icon: apiserver`). The CLI measures where each used icon's footprint lies in its SVG and
inlines the icon as a data URI, so the SVG is self-contained. Unknown icons fall back to plain
blocks.

D2 styles that apply in isometric mode: `style.fill` (block color; hex colors are shaded per
face), `style.elevation` (block height in px), and `width`/`height` (footprint; nodes without
them get a square footprint, `--footprint` px, default 80).

The wasm module cannot read directories, so write the measurements to a manifest once with the
CLI:

```sh
graphfu layout --icon-pack assets/isometric/cloud-native-isometric-icons \
  --write-icon-pack cloud-native-isometric-icons.json
```

From JavaScript, pass the manifest and the URL the pack directory is served from (icon paths in
the manifest are relative to it):

```ts
const pack = await (await fetch("/cloud-native-isometric-icons.json")).json();
const svg = layout(source, {
  projection: "isometric",
  iso: { iconPack: pack, iconBaseUrl: "/icons/cloud-native-isometric-icons/" },
});
```

## Animation and status lights

Diagrams can show what is live. The animation is CSS inside the SVG, so it plays wherever the SVG
is shown, including through `<img>` (no script needed). Viewers who ask for reduced motion see it
still. Rasterizers that ignore CSS animation, such as resvg, draw the still diagram.
`--no-animations` (`svg: { animations: false }` from JavaScript) also draws it still.

```d2
api: API {icon: aws/lambda; style.animated: true; style.led: "#22c55e"}
worker: Worker {icon: aws/lambda; style.animated: true; style.led: ["#22c55e"; "#f59e0b"; "#ef4444"]}
queue: Queue {style.animated: true}
api -> queue: jobs {style.animated: true}             # solid: beads travel along it
queue -> worker {style.animated: true; style.stroke-dash: 4}  # dashed: the dashes march
```

- **Edges** with `style.animated` flow from source to target at one steady speed.
- **`style.led`** lights a node's status lights in a color, and works without animation. In
  the flat view the light is a dot in the node's corner. In the isometric view it relights
  the lights in the node's icon: the side-panel light on compute modules, port lights on
  chassis, the robot's antenna, the gate post's lamp, and a host chassis's status light.
- **Animated nodes** blink their lights, or cycle through the colors when `style.led` lists
  several. Nodes without lights pulse instead: an outline swells around flat nodes, and a ring
  ripples across the floor around isometric blocks (and every animated node in the plan view).

Icon artwork can add lights of its own: an element with `class="gl-led"` is one. Its `fill` and
`opacity` are its unlit look.

Where SVG can't go (chat tools, wikis, slides), write a PNG instead. Both are `.png` files:

```sh
graphfu layout live.d2 --format png  -o live.png   # the still diagram
graphfu layout live.d2 --format apng -o live.png   # animated PNG, looping
```

An animated PNG (APNG) holds a 2.4-second loop. Each animation is stretched or squeezed slightly
so it repeats a whole number of times in the loop, and the loop has no visible jump. `--fps`
(default 20) sets the frame rate and `--scale` (default 2) the pixels per SVG unit. Both trade
smoothness or sharpness against file size. Each frame stores only the region that changed. A
diagram where nothing moves is written as a plain PNG. Viewers that don't play APNG show the
first frame.

## WebAssembly

Build with [wasm-pack](https://github.com/drager/wasm-pack). Pick `--target web` for browsers or ES
modules, `bundler` for Vite or webpack, and `nodejs` for Node CommonJS:

```sh
wasm-pack build crates/graphfu --release --target web --out-dir pkg
```

```ts
import init, { layout, layoutGeometry, version } from "./pkg/graphfu.js";

await init(); // only needed for --target web

const svg = layout("a -> b -> c", { strategy: "layered", svg: { edgeCornerRadius: 6 } });
const geometry = layoutGeometry("a -> b -> c"); // nodes, ports, edges, canvas
```

The options argument is optional, and any field you leave out keeps its default. Errors, such as D2
parse failures or bad options, are thrown as JS `Error`s. The generated `.d.ts` declares the
`LayoutOptions` and `SvgOptions` interfaces.

The CLI depends on `clap` and filesystem access, so it is compiled only for native targets.
The wasm build contains only the library and its bindings.
