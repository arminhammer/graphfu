# graph-layout-client

Lays out D2 diagrams with `graph-layout-engine`. The crate has two front ends:

- **Native CLI** (`graph-layout-client`): turns D2 into SVG or geometry JSON.
- **WebAssembly module**: the same layout, imported from JavaScript or TypeScript.

Both call the same library functions in `src/lib.rs`: `layout_svg` and `layout_geometry`.

## CLI

```sh
cargo run -p graph-layout-client -- diagram.d2 -o diagram.svg --strategy layered
cargo run -p graph-layout-client -- diagram.d2 --format json   # geometry JSON

# Input defaults to stdin and output to stdout:
printf 'a -> b\nb -> c\n' | graph-layout-client > diagram.svg
```

## Isometric view

`--projection isometric` draws the layout as a 30° isometric floor plan. Nodes become blocks
standing on square footprints, containers become zones on the floor with a title ribbon along
their front edge, and edges run along the floor with a direction badge at their midpoint.

The icon pack is a git submodule (see `assets/isometric/README.md`):

```sh
git submodule update --init
cargo run -p graph-layout-client -- crates/graph-layout-client/examples/argo-isometric.d2 \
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
graph-layout-client --icon-pack assets/isometric/cloud-native-isometric-icons \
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

## WebAssembly

Build with [wasm-pack](https://github.com/drager/wasm-pack). Pick `--target web` for browsers or ES
modules, `bundler` for Vite or webpack, and `nodejs` for Node CommonJS:

```sh
wasm-pack build crates/graph-layout-client --release --target web --out-dir pkg
```

```ts
import init, { layout, layoutGeometry, version } from "./pkg/graph_layout_client.js";

await init(); // only needed for --target web

const svg = layout("a -> b -> c", { strategy: "layered", svg: { edgeCornerRadius: 6 } });
const geometry = layoutGeometry("a -> b -> c"); // nodes, ports, edges, canvas
```

The options argument is optional, and any field you leave out keeps its default. Errors, such as D2
parse failures or bad options, are thrown as JS `Error`s. The generated `.d.ts` declares the
`LayoutOptions` and `SvgOptions` interfaces.

The CLI depends on `clap` and filesystem access, so it is compiled only for native targets.
The wasm build contains only the library and its bindings.
