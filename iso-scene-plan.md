# Semantic isometric diagrams: implementation plan

> **Crate names**: `graph-layout-iso-icon` and `graph-layout-iso-scene` are now one crate, `graph-layout-iso` (the icon generator is its `icon` module); `graph-layout-client` and the `iso-icon` binary are now the `graph-layout` crate and its `graph-layout` binary (`graph-layout layout`, `graph-layout icon`). The project has since been renamed to `graphmason`: read `graph-layout*` below as `graphmason*`.

Join the layout engine (`graph-layout-engine`) and the isometric icon generator
(`graph-layout-iso-icon`). Icons are generated on the fly from what each node *is* (a pod, a
Kubernetes node, `aws/lambda`, …). Hosts and replica groups are combined into composite blocks
before layout. The same layout can be shown as an isometric view or a top-down view without
being recomputed.

## Goals and constraints

1. **Classic layouts stay unchanged.** Non-isometric diagrams keep today's layout and
   rendering, byte for byte. Everything new is opt-in.
2. **The layout does not depend on the view.** The layout is computed once. Switching between the
   isometric view and the top-down plan view re-renders and never re-runs the layout.
3. **The engine knows nothing about icons.** Semantics and composition live outside
   `graph-layout-engine`. The engine only gains small, general rendering features.
4. **wasm stays possible.** No rasterization (resvg) is needed for generated icons. Their
   geometry is computed analytically.

## Current state

- **Engine:** parses D2 into a `GraphDocument` and runs the layout (`PortfolioEngine`).
  `svg/iso.rs` projects the 2D layout as a floor plan. It draws a floor pass (zones, edges,
  labels) in layout coordinates under one `matrix(…)` transform, then a block pass in screen
  coordinates. Leaf nodes are prisms or an `IsoIcon` (`<image href>`, `viewBox`, `anchor`,
  `footprint_width`) fitted to a centered **square** footprint (`emit_icon`).
- **Client:** in isometric mode `layout_geometry` applies `square_footprints` (80 px default)
  and `iso_spacing`. **The layout therefore currently differs by projection**, which this plan
  removes. `icon:` keys are looked up in an external icon pack (a git submodule), measured by
  rasterizing with resvg (native only).
- **iso-icon:** procedural compute modules, containers, catalog shapes, network/bucket/disk-stack
  bodies, and embedded AWS and CNCF artwork. `generate_mixed_stack` composes shelves of up to 27
  per section. `generate_hosts` draws a chassis per host with workloads on top. Its 128 × 74
  screen pitch per grid cell already matches the engine's 30° projection.

## Core concepts

### Layout profile vs. view

| Concept | Values | Decides |
|---|---|---|
| **Layout profile** | `diagram` (today's classic) · `spatial` (square footprints, iso spacing, composition) | the `LayoutResult` |
| **View** | `flat` (existing `render_svg`) · `plan` (new, top-down) · `isometric` | only the SVG |

- `isometric` and `plan` both render a `spatial` layout, so switching between them never
  re-runs the layout.
- For compatibility, `projection: isometric` with no profile set implies `spatial`.
- The `diagram` profile skips classification and composition, so its output is unchanged.
- A `spatial` layout can technically be drawn in `flat` view, but labels won't fit inside
  80 px squares. Steer users to `plan` view. `flat` stays paired with the `diagram` profile.

### Scene, computed once

```
D2 ─▶ parse ─▶ [spatial only: classify ─▶ compose ─▶ size] ─▶ layout ─▶ Scene
Scene ─▶ render(view = isometric | plan | flat) ─▶ SVG          (pure, cheap, repeatable)
```

`Scene` is a serde type holding the `LayoutResult`, the `CompositeMap`, each node's kind,
and the generated icon geometry. Rendering is a pure function of `(Scene, View)`.

### Layout depends only on the profile

Footprints, spacing, `container_header_height = 0` (titles go in the front-edge band in both
views), and the back-side padding for tall composites are all set by the profile, never by the
view. The one tradeoff: plan view shows that padding as slightly generous empty space behind
tall hosts.

## Design decisions

1. **New crate `graph-layout-iso-scene`.** It depends on the engine and on iso-icon, and the client
   depends on it. Classification, composition and sizing can be tested without the CLI or wasm,
   and iso-icon stays a pure renderer.

2. **How a node says what it is.** Use D2 `icon:` with namespaced keys: `k8s/pod`, `k8s/node`,
   `k8s/deployment`, `aws/lambda`, `cncf/argo`, `catalog/server/server-cube`.
   - `icon:` already works on containers as well as leaves:
     `node-1: { icon: k8s/node; web: { icon: k8s/pod } }`.
   - D2 `classes` cut the boilerplate: `classes: { pod: { icon: k8s/pod } }` and then
     `class: pod`.
   - Unknown keys fall through to the existing icon-pack path.
   - A dedicated D2 key was rejected because unknown keys become child nodes in the lowering.

3. **`Kind` registry** (a table, not hard-coded branches):
   `key → { role, body, default color, default footprint }`.
   - Roles: `Host` (k8s node, EC2, ECS instance), `Workload` (pod, task, container),
     `ReplicaGroup` (deployment, replicaset, statefulset, ASG), `Resource` (svc, configmap,
     pv…), `Network`, `Storage`, `Plain`.
   - Bodies map onto existing iso-icon types: `StackIcon::{Compute, Catalog, Container}`, and
     `Mount::{Network, Bucket, DiskStack}` through `Artwork::builtin`.

4. **Composition rules**, applied bottom-up and run before layout (`spatial` profile only):

   | Pattern | Becomes |
   |---|---|
   | `Host` container whose children are workloads | one leaf rendered with `generate_hosts` (one host) |
   | Sibling `Host`s inside a cluster or pool | stay separate leaves; the cluster stays a floor zone |
   | `ReplicaGroup` of workloads, not on a host | one leaf rendered with `generate_mixed_stack` |
   | `Host > ReplicaGroup > Pods` | pods flattened onto the host's shelves, in order, tinted per group |
   | Non-workload child of a host (configmap, svc) | hoisted to the host's parent as a sibling, edges kept |
   | Namespace, VPC, cluster, or unknown containers | unchanged (floor zones) |

   The output is a rewritten `GraphDocument` plus a
   `CompositeMap { member_id → (composite_id, slot) }`.

5. **Edges into collapsed members.**
   - First: retarget the edge to the composite node.
   - Later: end the edge at the member's slot (a floor point). The isometric view adds a
     vertical drop line from the floor up to the module.
   - Edges between members of the same composite are dropped, with a count recorded in a
     `data-` attribute.
   - Edge IDs are kept so the analyzer and corpus tooling still line up.

6. **Analytic, floor-space geometry.** iso-icon returns its geometry directly instead of having
   it measured by rasterizing:
   ```rust
   pub struct Placed {
       pub body: String,          // SVG fragment
       pub view_box: [f64; 4],
       pub anchor: [f64; 2],      // footprint origin in viewBox units
       pub footprint: [f64; 2],   // floor extent along x / y
       pub height: f64,
       pub slots: Vec<Rect>,      // member slots, in floor coordinates
   }
   ```
   One `Kind` resolves to `{ iso: Placed, plan: Placed }` sharing one footprint. Isometric
   view projects slots; plan view uses them as they are.

7. **Inline output instead of a base64 `<image>`.** `IsoIcon` gains an inline-fragment source,
   emitted as `<symbol>`s in `<defs>` with `<use>`, which dedupes repeated pods. This needs an
   **ID prefix** option in iso-icon, because `art-{i}` and `title` are global IDs today and would
   collide. Embedded artwork is deduplicated by hash.

8. **Plan view is the isometric floor pass without the projection.** The floor pass uses the
   identity transform instead of the projection matrix. In the block pass each block becomes its
   footprint tile with flat artwork. `iso.rs` becomes a renderer parameterized by view (or gets a
   sibling `plan.rs` that shares the floor helpers). Floor geometry is therefore identical in both
   views, and `render_svg` is untouched.

9. **Plan renderings in iso-icon.**
   - Compute module: its top-face artwork on a square.
   - Network, bucket, disk stack: the round or square top outline with the artwork.
   - Host: the chassis rectangle with a slot grid.
   - Stacks: the top module of each cell with a layer-count badge.

## Phases

### Phase 0: make iso-icon embeddable
- Move `clap` and `anyhow` behind a `cli` feature. `Container` derives `clap::ValueEnum`, and
  `Catalog::load` returns `anyhow::Result`; switch it to the crate `Error`.
- Add an ID-prefix option for generated SVG.
- Add the `Placed` API (floor-space geometry, isometric and plan renderings) for single icons,
  stacks and hosts. Unit-test its numbers against the shelf and chassis constants.
- Check `cargo build --target wasm32-unknown-unknown` and measure how much the embedded artwork
  adds to the wasm size. If it is large, gate it behind an `artwork` feature that is on by
  default.

### Phase 1: separate layout from view (no behavior change)
- Client: add `LayoutProfile`, a `Scene` type, and `layout_scene()` and
  `render_scene(&Scene, View)`. `layout_geometry` and `layout_svg` become thin wrappers.
- Move `square_footprints` and `iso_spacing` from projection-gated to profile-gated.
- wasm: `layoutScene(source, opts)` returns a handle, plus `renderScene(handle, view)`, so the
  view toggles without re-running the layout.
- Guard tests:
  - Classic flat output is byte-identical to `main` across the corpus. Analyzer benchmark scores
    do not move.
  - Existing isometric output is byte-identical.

### Phase 2: engine rendering support (`svg/iso.rs`, `IsoIcon`)
- `IsoIcon` gets `footprint: [f64; 2]` alongside `footprint_width`. `emit_icon` maps the icon's
  footprint onto the node's bbox instead of a centered square.
- Add an inline-fragment icon source with `<defs>` symbols and `<use>`.
- Use the icon's height when building the drawing bounds.
- Add the plan view: the same floor pass with the identity transform, and the block pass drawing
  footprint tiles.
- Tests alongside `icons_replace_blocks_when_the_key_resolves`.

### Phase 3: `graph-layout-iso-scene`, classify and render leaves
- Kind registry and `classify(&GraphDocument) -> Kinds`.
- Every leaf with a known kind gets a generated icon: `aws/lambda` becomes a compute module in
  the category color, S3 a bucket, a load balancer a network appliance.
- Default footprints come from the kind, so a pod is small and a server is large.
- The client resolves icons through the scene crate. The external icon pack remains the
  fallback.
- Milestone: an AWS architecture D2 renders fully generated, without the submodule, in both
  isometric and plan views.

### Phase 4: composition before layout
- `compose(doc, kinds) -> (GraphDocument, CompositeMap)` implementing the rules above, including
  edge retargeting.
- Sizing: the composite leaf gets `width`/`height` from `Placed.footprint` times one
  `scene_scale` constant (set from the default 80 px footprint per module cell).
- Pad tall composites on their back sides in proportion to height, so the layout reserves the
  floor they hide. This padding is part of the profile and is the same in both views.
- Milestone: a k8s example with a cluster zone, three nodes carrying mixed pods, a deployment
  spread across them, and a svc in front.

### Phase 5: edges to members and polish
- Per-slot endpoints in floor space, plus drop lines in the isometric view. Emit them in the block
  pass, inside the composite's group, so painter's order stays correct.
- Member `<g data-node-id>` wrappers so hover and the analyzer still see pods.
- Color pods per deployment.
- DaemonSet expansion: one pod per host in the same cluster.
- Expose the scene options through wasm (`profile: "spatial"`, view, registry overrides as JSON).

### Phase 6: tests and examples
- Cucumber features in the scene crate covering composition rules, edge remapping and
  determinism.
- **View invariance:** render one scene in both views. Map isometric node and edge positions back
  through the inverse projection and assert they equal the plan positions.
- **Determinism:** `layout_scene` run twice on the same input serializes to equal results. The
  `Auto` strategy races several strategies, so it must be deterministic, and nothing
  view-dependent may reach `LayoutConfig` or the scorer.
- Snapshot SVGs of the examples, and run the analyzer over composed outputs to catch overlaps.
- Rewrite `argo-isometric.d2` to use namespaced keys, keeping one icon-pack example.

## Risks and open points

- **Painter's order:** a composite is one block, so the existing back-to-front sort holds. Drop
  lines must be drawn in the block pass, inside the composite's group.
- **Units:** the engine uses px and iso-icon uses its 128-pitch grid. A single `scene_scale`
  converts between them.
- **Member labels:** the chassis shows the host's name. Pod names would appear only as
  `<title>` tooltips and `data-` attributes, unless floor labels are wanted.
- **Defaults to revisit:** `icon:`/`class:` as the semantic hook, and hoisting non-workload
  children out of hosts (rather than rejecting them).

## Optional later step: animated view switch

Both views are affine transforms of the same floor. A single SVG could contain both and animate
between them, by tweening the floor matrix and fading blocks into tiles. That gives a smooth
toggle with no new layout. It only requires keeping the two views structurally parallel.

## Progress

### Phase 0: done
- `graph-layout-iso-icon` features: `cli` (the `iso-icon` binary; pulls in clap, anyhow, serde)
  and `artwork` (the embedded AWS and CNCF SVGs). Both are on by default. `Catalog::load` returns
  the crate `Error` (new `Error::UnknownShape`), and `Container` has `ALL` and `from_name`, so
  the library builds without clap, including for `wasm32-unknown-unknown`.
- Measured wasm cost (release, `opt-level = "s"`, LTO): about 3.0 MB with `artwork` (1.08 MB
  gzipped) and about 600 KB without it. The client's own wasm is 2.0 MB, so web builds should
  leave out `artwork` unless they need it.
- Every generated document's IDs (`title`, `art`, `art-{i}`) can take a prefix. With an empty
  prefix, output is byte-identical to before; this was checked against CLI snapshots.
- `place_icon`, `place_stack` and `place_host` return a `Placed`: the isometric SVG, a top-down
  `plan` SVG (its `viewBox` is the footprint), and a `Placement`. A `Placement` holds the
  `viewBox`, the screen `origin` of the footprint's back corner on the ground, `footprint`
  (floor units along x and y), `height`, and one floor-space `Slot` per icon, plus `anchor()`
  and `footprint_width()` for the engine's existing `IsoIcon` fields.
  - Floor units: one unit projects to `cos 30°` horizontal `viewBox` units, the engine's own
    projection. Cell 130, pitch 147.8, shelf 444.6, shelf thickness 12, chassis 104, layer
    pitch 188.
  - The artwork's 128 × 74 grid is about 0.3 % off true isometric, so vertical positions agree
    to within about 1.5 units over a shelf.
- Plan rendering: shelves or the chassis (with a platform accent strip on the front edge), the
  topmost icon per cell, and an `×n` badge where icons are stacked. Compute modules show their
  top face; containers and catalog shapes show a tile; network, bucket and disk-stack show a
  disk with the artwork.

### Phase 1: done
- Client: `LayoutProfile { Diagram, Spatial }`, `LayoutOptions.profile` (when unset,
  `isometric` implies `spatial` and `flat` implies `diagram`), `Scene { profile, layout }`,
  `layout_scene`, `render_scene` and `render_scene_with_icons`. `layout_geometry`, `layout_svg`
  and `layout_svg_with_icons` are thin wrappers over them.
- `square_footprints` and `iso_spacing` depend on the profile only.
- CLI: `--profile diagram|spatial`.
- wasm: `layoutScene(source, options)` returns a `Scene` handle with `render(options)`,
  `geometry()` and `profile()`.
- Tests: the profile decides the layout and the projection does not; rendering a scene equals
  `layout_svg`; scenes are deterministic and round-trip through JSON exactly (the client's
  tests enable serde_json's `float_roundtrip`).
- Regression: flat and isometric SVG and JSON output for all 73 D2 files in the repo match the
  pre-change client byte for byte.

### Phase 2: done
- `IsoIcon` gains optional `footprint` (rectangular floor extent), `inline` (an SVG document
  embedded instead of linking `href`) and `plan` (the top-down drawing). Icons with a
  `footprint` are fitted inside the node's rectangular footprint. Icons without one keep the
  old centered square, with the same output.
- Inline documents become one `<symbol>` per icon key in `<defs>`, drawn with `<use>`. The root
  declares `xmlns:xlink` only when symbols are present, so output without inline icons is
  unchanged.
- `render_plan_svg` (engine) and `Projection::Plan` (client, CLI `--projection plan`, wasm
  `"plan"`, implying the spatial profile).
  - It emits the same floor pass as the isometric view under the identity transform, without
    floor shadows.
  - Blocks become their footprint with the label inside. Icons use their `plan` drawing; icons
    without one show their artwork on a footprint tile.
- Tests:
  - The floor layer is byte-identical between the two views.
  - Plan tiles sit exactly on the layout's bounding boxes.
  - Inline icons are shared symbols, correctly scaled and anchored on rectangular footprints.
- Regression: all 438 snapshot outputs are unchanged, and the engine's 56 cucumber scenarios
  pass.
- Found while previewing: identical artwork repeats in every stacked cell (a 28-module stack is
  about 275 KB and compresses 15×). The artwork deduplication item in the plan matters for
  real diagrams.

### Phase 3: done
- New crate `graph-layout-iso-scene` (features: `artwork`, on by default, forwarding to
  iso-icon).
  - `Registry` of `Kind { role, body, platform, size }`. `Role` covers Host, Workload,
    ReplicaGroup, Resource, Network, Storage, Plain and Zone. `Body` covers embedded artwork
    (optional mount and color), a module with an inline mark, a catalog shape, a container
    shape, an empty host chassis, or none.
  - Built-in table: `k8s/node`, `k8s/pod`, the controllers (`deployment`, `replicaset`,
    `statefulset`, `daemonset`, `job`, `cronjob`), `k8s/cluster` and `k8s/namespace` (zones),
    `k8s/svc`, `ingress`, `pv`, `pvc`, `configmap`, `secret`, `ecs/instance`, `ecs/task`,
    `aws/ec2` (host, `ec2` platform), `aws/ec2-auto-scaling`.
  - Fallbacks: `aws/*` and `cncf/*` use the artwork's default body (its role follows the
    body), `catalog/<shape>` and `container/<shape>`. Other keys, including bare names and
    icon-pack paths, name no kind, so existing diagrams are unaffected.
  - Pods use a hand-drawn wheel mark (`POD_MARK`) in Kubernetes blue, so Kubernetes kinds need
    no embedded artwork.
  - `classify` (kinds of nodes and containers by ID), `generate_icons` (one `IsoIcon` per used
    leaf key, inline isometric and plan drawings, exact footprint, ID prefix `gl-k{n}-`),
    `size_leaves` (one cell is `side` px, times `Kind::size`: pods 0.75, servers and EC2
    1.25; hosts keep their shelf proportions), `Kind::place`, `to_iso_icon`.
- iso-icon: `Artwork::from_svg` and `Artwork::into_icon(mount, color, recess_depth)` replace the
  CLI's private mapping, with byte-identical CLI output.
- Client: in the spatial profile, `layout_scene` generates icons and sizes their nodes before
  layout, and `Scene.icons` carries them (serialized only when non-empty). Rendering takes
  generated icons first and the icon pack second. `iso.generatedIcons` (CLI
  `--no-generated-icons`) turns generation off. The client's `artwork` feature (default)
  forwards to the scene crate.
- Example: `crates/graph-layout-client/examples/aws-isometric.d2` renders fully generated in
  both views without the submodule.
- Regression: the 438 client outputs (73 D2 files in flat, isometric and plan views, SVG and
  JSON), the argo icon-pack render and the iso-icon CLI outputs are byte-identical to Phase 2.
- Gaps found:
  - Catalog shapes (for example `catalog/cloud/aws_front`, Kubernetes resources) still use a
    plain plan tile.
  - Generated host chassis as leaves carry no name; the floor label names them.

### Phase 4: done
- `compose(doc, registry, side) -> Composition { doc, icons, members, internal_edges }` and
  `prepare` (compose, then leaf icons and sizes) in `graph-layout-iso-scene`.
  - A host container becomes a `place_host` chassis named after its label. Its workload leaves
    are filled in first (in source order), then the pods of each replica group container inside
    it. Its other leaves are hoisted to the host's parent with their IDs unchanged. Any other
    child container, or a group holding anything but workload leaves, leaves the host as it is.
  - A replica group container of workload leaves that is on no host becomes a `place_stack`.
  - Group tints are assigned by group name in order of first appearance (grape, emeraude,
    carrot, magenta, lagoon, poussin), so a deployment spread over several nodes has one color.
    Loose pods keep Kubernetes blue. `Kind::stack_icon(tint)` was split out of `Kind::place`.
  - Composite nodes keep the container's ID, label, style, `near` and pinning. Their `icon:`
    becomes `compose:<id>`, and their size is the footprint at `side / CELL` px per floor
    unit.
  - `Member { composite, slot }` for every combined node (slot in fill order) and every group
    flattened onto a host (no slot).
  - Edges to members are retargeted to the composite (ports dropped). Edges that end up
    inside one composite are removed and listed by composite.
- Back padding: `Placed::pad_back(pad)` in iso-icon grows the footprint toward `-x` and `-y`
  while the isometric drawing stays put. The plan drawing gets the empty band. Composites use
  `BACK_PAD = 0.35 × height`. Padding is a property of the generated icon, so both views and
  the layout agree, and the engine is unchanged.
- Client: `layout_scene` runs `prepare` in the spatial profile. `Scene` gains `members` and
  `internalEdges` (serialized only when non-empty).
- Example: `crates/graph-layout-client/examples/k8s-isometric.d2` has a cluster zone, an
  ingress and a service, three nodes with mixed pods, a `web` deployment spread over all three,
  an `api` deployment, a hoisted config map and volume, and a cron job stack.
- Regression: all 438 original outputs are unchanged.
- Seen in the preview, for Phase 5:
  - Edges to a host end at its padded footprint edge, not at the member's module.
  - Pod names appear only as IDs in the scene, not in the drawing.

### Phase 5: done
- Edges and composites. Two versions were rejected in review:
  - Dashed risers ran from the routed end up the block, across its top and into the member.
    They started in the reserved floor, climbed in mid-air and crossed other pods.
  - Edges ending on the block, with the member outlined and a short climb up a front wall. This
    was cleaner, but still drew edges that meant "somewhere in there".
- Final rule: only things that are connected to as a whole are combined. A host or replica
  group is left as a zone of separate blocks when an edge touches anything that would end up
  inside it: a pod, or a replica group on a host. That includes edges between two of its own
  pods.
  - Edges to the host or group itself are fine, and so are edges to the leaves moved out of a
    host.
  - Copies of a connected daemon set count as connected.
  - So edges are never retargeted. `edge_members`, `internal_edges`, `EdgeMembers` and the
    riser drawing were removed. `Composition.doc.edges` equals the source edges, apart from
    daemon set fan-out.
- Edges reach what is drawn:
  - Generated icons report their `body` (the unpadded part of the footprint, from
    `Placement.body`; `pad_back` shifts it). The engine's `IsoIcon.body` carries it.
  - Before drawing, the engine moves edge ends that stop in a block's reserved floor onto its
    body, in the floor pass shared by both views. The end is carried along its last segment.
    When that misses, the last segment slides sideways along a perpendicular segment before it.
    A straight two-point edge is moved into the range both ends share, or bent into a dogleg.
    Output without icon bodies is unchanged.
- Hover and analysis: every member gets `<g data-node-id="<member>" data-member-of="<block>">`
  with its label as `<title>`, and an invisible hit area: the box's silhouette in isometric,
  its footprint in plan.
- Per-deployment tints were done in Phase 4.
- DaemonSets:
  - `Kind::every_host` (set for `k8s/daemonset`). A daemon set container of workload leaves, or
    a daemon set leaf, beside hosts is copied into every sibling host as `<host>.<name>` and
    removed.
  - Leaf hosts are promoted to containers so they can receive copies.
  - Edges to the daemon set or its pods fan out to one edge per copy, with IDs `<id>#n`.
  - `Composition.copies` maps source IDs to the copies.
- Options:
  - `KindSpec` (serde, `deny_unknown_fields`) and `Registry::define` add or override kinds from
    data, using `like`, `role`, `artwork`, `shape`, `color`, `platform`, `size` and
    `everyHost`. Unknown values are a `SpecError`.
  - Client `iso.kinds` (wasm, with TS types) and CLI `--kinds <json>`. A bad spec is
    `ClientError::Kind`.
  - `profile` and the view (`projection`) were already exposed in Phase 1.
- The k8s example adds a `log agent` daemon set, giving one teal pod per node.
- Regression: all original outputs are unchanged.

### Phase 6: done

- Scene BDD features: `crates/graph-layout-iso-scene/tests/features/composition.feature`, a
  cucumber runner like the engine's, with 9 scenarios:
  - hosts become blocks with their pods in slot order and one hover target per member;
  - non-workloads move out of a host, and a replica group on no host becomes a stack;
  - other containers stay zones, and edges are kept as they are;
  - a host or group with an edge into it stays a zone;
  - daemon set copies, and edges to a daemon set fan out;
  - composing is deterministic.
- `crates/graph-layout-client/tests/views.rs`, on the k8s, AWS and Argo examples:
  - In both views every icon stands on the same floor spot: the isometric `<use>` anchor,
    projected back to the floor, is the plan picture's center.
  - Layout is deterministic, comparing the scene JSON across runs.
  - No two leaves overlap.
- Examples: the icon-pack Argo example is now `argo-icon-pack.d2`, and the README points to
  it. A new `argo-isometric.d2` uses only generated kinds (`k8s/*`, `cncf/argo`,
  `cncf/kubernetes`, `cncf/etcd`, a catalog shape), with deployments, a stateful set and a
  worker node.
- Regression: all original outputs are byte-identical, including the renamed icon-pack
  example and its pack render.

### Phase 7: context-driven layering (done)

What a host or set becomes depends on what the diagram holds:

- **Block**: a host holding only leaves is one chassis with its pods on its shelves. Its other
  leaves move out beside it. A host connected to one of its pods is a level instead.
- **Level**: a host holding a set, and every set (deployment, daemon set, cron job, …, or a
  pod that lists its containers), stays a container and is drawn as a plate under its
  children.
  - It gets `style.elevation` (0.1 cell), plus a fill and stroke unless the author set them.
  - Hosts use the platform color, which is Kubernetes blue for `k8s/node`.
  - Sets get a tint per name, so a deployment has one color on every node.
  - A set's pods are laid out in a near-square grid.
  - Everything on a level stays where the author put it.
  - Sets are always levels, not stacks: the fixed shelf artwork left small sets standing in a
    corner of a large empty slab, while a plate grows to fit its pods.
- **Daemon sets**: a one-pod set is copied onto every node beside them, so those nodes become
  levels.
- **Engine**: a container with `style.elevation` is a plate.
  - Isometric view: an opaque top, with both front sides hanging below its front edges. The
    sides are drawn in floor units, with a drop of `h` drawn as a step of `h` along both axes.
  - Plan view: an opaque tile.
  - Children are not lifted and edges stay flat, while the plate still reads as raised over
    the floor around it.
  - Containers without `elevation` draw as before. No tracked D2 file sets it.
- Tests:
  - compose unit tests and the 11-scenario feature rewritten for blocks and levels;
  - an engine test for plate drawing in both views;
  - `views.rs` still passes (same floor spots, determinism, no overlaps).
- Examples: `k8s-isometric.d2` gains a staging cluster of pods-only nodes, so both rules show.
  The README describes the layering.
- Regression: all original outputs are byte-identical.

### Phase 8: chassis levels and corner badges (done)

- Host levels are dressed as their machine's chassis instead of a generic plate. Children
  are still laid out separately, so nothing is packed into an SVG.
  - Engine: `PlateSkin` (top, front, side and vent colors, accent, platform name, badge).
    `IsoRenderOptions.plates` holds skins by the level container's `icon:` key.
  - A skinned level with `style.elevation` is drawn as the chassis artwork's proportions
    scaled to the plate's thickness:
    - a light top;
    - a dark front face with the accent stripe, the platform badge, the platform and the
      level's name, drawn in face-local units with `matrix(1 0 1 1 …)` inside the floor
      layer;
    - a vented side with a status light.
  - In plan view, the front folds down into a name band along the front edge.
  - Scene: host levels get the chassis skin from `graph_layout_iso_icon::platform` (now
    public) and are 0.4 cell thick. `Composition.plates` carries the skins, and so does
    `Scene.plates` in the client.
- Edge direction badges sit on the bend nearest the middle of the edge's length, pointing
  along the segment leaving it. Bends between nearly collinear segments don't count, and
  straight edges keep the midpoint.
- Regression: every flat output and every layout JSON is byte-identical. The isometric and
  plan SVGs of the 66 fixtures with directed edges, and the argo pack render, differ only in
  the badge lines.
- No redundant names: a host block's chassis shows the host's name, so `IsoIcon.named` (set by
  the scene for host blocks) suppresses its floor label. Its plan drawing gains the chassis
  name band along the front edge, with the platform badge, platform and name. The band lies
  under the cells, so only a third row of pods covers it. Chassis levels never had a separate
  label.

### Phase 9: steps, bare hosts and top-down catalog shapes (done)

- Steps: in the isometric view an edge crossing a level's front or right edge goes down its
  side and back along its foot to its drawn course: the floor around a level is a plate's
  height lower, so `(x, y)` outside stands below `(x − h, y − h)`. Edges ending at the level
  itself climb to its top edge. Hops move onto the pieces of their segments; badges keep the
  original polyline. Back edges have no visible side and get no step; the plan view is
  unchanged.
- Bare hosts: a host leaf (a node with no pods) becomes a `compose:<id>` block, an empty
  chassis carrying its name in both views, with `named` set so it has no floor label.
- Top-down catalog shapes: `Catalog::load` records what each horizontal surface shows (prism
  tops with their edge, flat polygons, artwork laid on top) while drawing, highest last, as
  the shape's plan. Clouds are drawn as their face laid flat; configuration and config-map
  boxes use the container plan, which now shows the front's mark. Glass (the VM case) is
  recorded see-through.

### Phase 10: artwork deduplication and animated view switch (done)

- Artwork deduplication (`graphmason-iso`):
  - Multi-icon stacks (`generate_stack`, `generate_mixed_stack`, `place_stack`), multi-host scenes
    (`generate_hosts`, `place_host`), custom container shelves (`generate_containers`), catalog
    mounts with embedded `<image>` artwork (`Network`, `Bucket`, `DiskStack`), and top-down `plan`
    shelves now hoist repeated `<image>` artwork into one root `<defs>` block (`ArtDefs`)
    referenced by `<use>` instead of duplicating identical base64 SVG payloads in every cell.
  - Measured savings on CLI builds with exact `0 px diff` visual parity:
    - 27-module `aws/lambda` compute stack: `116,043 B → 51,878 B` (**2.24× smaller**,
      `27 → 1` `<image>` defs);
    - 9-bucket `aws/simple-storage-service` catalog stack: `131,927 B → 109,972 B`
      (`9 → 1` `<image>` defs);
    - 10-container `software-package` shelf: `54,439 B → 33,101 B` (**1.64× smaller**,
      `10 → 1` `<image>` defs).
  - Single-icon documents and containers (`generate`, `generate_containers` with `<= 1` source,
    `place_icon`) remain byte-identical.
  - Multi-icon documents whose artwork does not repeat gain only the `<defs>` wrapper
    (`examples/iso-icon/builtin-artwork.json`: `112,338 B → 112,484 B`, +146 B, 0 px diff).
  - Checked against Phase 7D: the 50 flat corpus drawings, the 18 TALA presets, and the
    isometric and plan views of 14 CloudFormation examples and 4 corpus diagrams are
    byte-identical.
- Animated isometric↔plan view switch (`graphmason-engine`, `graphmason`, CLI & WASM):
  - `render_view_switch_svg` emits one document containing the shared floor group, isometric
    extruded blocks, and plan footprint tiles anchored to the floor group, tweening continuously
    between the centered isometric projection `M(0)` and identity plan transform `M(1)` while
    cross-fading hanging plate sides / isometric blocks into plan tiles and chassis name bands
    (with deduplicated zone-badge `<symbol>`s).
  - Live SVGs (`data-projection="switch"`) autoplay when `animations` is true, pause cleanly on
    `prefers-reduced-motion: reduce`, and support zero-relayout CSS switching by setting
    `svg.dataset.view = "isometric"` or `"plan"`. `Clock` frames write plain SVG attributes with
    no `<style>` blocks, powering `--projection switch --format apng`.
  - Exposed across the public Rust API (`Projection::Switch`), CLI (`--projection switch`), and
    WASM TypeScript types (`Projection = "flat" | "isometric" | "plan" | "switch"`).
  - Classic `flat`, still `isometric`, and still `plan` outputs remain unchanged when `switch` is
    not selected.
