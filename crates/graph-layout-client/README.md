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
