# Isometric icon packs

Icon packs for the isometric renderer (`--projection isometric`). Each pack is a git submodule of
its upstream repository, left unmodified. Next to it sits a generated `<pack>.json` manifest that
tells the renderer where each icon's footprint lies inside its SVG, so the icon can be scaled and
placed on a node's floor cell. Icon `file` paths in the manifest are relative to this directory.

Only the submodule pointer (and any hand-written `<pack>.overrides.json`) is committed. The
manifest is generated from the submodule and git-ignored. After cloning, fetch the icons and
generate the manifest with:

```sh
git submodule update --init
scripts/iso_icon_manifest.py assets/isometric/cloud-native-isometric-icons \
  --attribution "Cloud Native isometric icons by Florian JUDITH and Marie DAO"
```

This needs `rsvg-convert` (librsvg) and Pillow.

## cloud-native-isometric-icons

- Upstream: <https://github.com/fjudith/cloud-native-isometric-icons>, pinned at
  `1e11959e41df2e17c08a970bac727ed2d545a89c`
- Manifest: `cloud-native-isometric-icons.json` (generated, not committed)
- Credit: Florian JUDITH and Marie DAO.

> **License is unresolved.** Upstream's `LICENSE` file is Apache-2.0, but its README says the
> assets are **CC BY-ND 4.0** (attribution, no derivatives, distribute the original README
> alongside). Reconcile this with the authors before any release that ships these icons.

## How the manifest is measured

```sh
scripts/iso_icon_manifest.py assets/isometric/cloud-native-isometric-icons \
  --attribution "Cloud Native isometric icons by Florian JUDITH and Marie DAO" \
  --sheet /tmp/sheet.png
```

The script rasterizes every icon and measures the footprint from its outline: the leftmost and
rightmost opaque columns are the block's vertical edges, and the lowest opaque pixel on each is a
floor corner. This is exact for block-shaped icons (cubes, servers, pods, containers) and
approximate for round ones (clouds, globes), which come out slightly large and raised. Correct
individual icons in `<pack>.overrides.json` (same keys, any of `anchor`, `footprintWidth`,
`viewBox`); the contact sheet draws the measured footprint over every icon for review.
