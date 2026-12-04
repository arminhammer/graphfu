# Isometric icon packs

Icon packs for the isometric renderer (`--projection isometric`). Each pack is a git submodule of
its upstream repository, left unmodified; nothing derived from the icons is committed. Fetch them
after cloning with:

```sh
git submodule update --init
```

Point the client at the pack directory and it finds where each icon's footprint lies inside its
SVG by itself, so the icon can be scaled and placed on a node's floor cell:

```sh
graph-layout-client diagram.d2 --projection isometric \
  --icon-pack assets/isometric/cloud-native-isometric-icons -o diagram.svg
```

## cloud-native-isometric-icons

- Upstream: <https://github.com/fjudith/cloud-native-isometric-icons>, pinned at
  `1e11959e41df2e17c08a970bac727ed2d545a89c`
- Credit: Florian JUDITH and Marie DAO.

> **License is unresolved.** Upstream's `LICENSE` file is Apache-2.0, but its README says the
> assets are **CC BY-ND 4.0** (attribution, no derivatives, distribute the original README
> alongside). Reconcile this with the authors before any release that ships these icons.

## How icons are measured

The client (`graph_layout_client::icons`) rasterizes each icon it uses with `resvg` and measures
the footprint from its outline: the leftmost and rightmost opaque columns are the block's
vertical edges, and the lowest opaque pixel on each is a floor corner. This is exact for
block-shaped icons (cubes, servers, pods, containers) and approximate for round ones (clouds,
globes), which come out slightly large and raised. Correct individual icons in
`<pack>.overrides.json` next to the pack directory (keys are icon paths below `svg/` without the
extension; fields are any of `anchor`, `footprintWidth`, `viewBox`, in the SVG's `viewBox` units).

The wasm module cannot read directories, so it takes the measurements as a manifest. Write one
with:

```sh
graph-layout-client --icon-pack assets/isometric/cloud-native-isometric-icons \
  --write-icon-pack cloud-native-isometric-icons.json
```

Icon `file` paths in the manifest are relative to the pack directory; serve that directory and
pass its URL as `iso.iconBaseUrl`.
