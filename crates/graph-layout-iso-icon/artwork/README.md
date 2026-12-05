# Embedded artwork

Flat SVG marks compiled into `graph-layout-iso-icon` and selectable by ID, e.g.
`iso-icon aws/lambda cncf/argo -o stack.svg` or `"artwork": "cncf/prometheus"` in an icon list.
`iso-icon --list-artwork` prints every ID. Files are copied unmodified from upstream by
`scripts/vendor-artwork`; `build.rs` indexes whatever is in these directories.

## aws/

- Source: AWS Architecture Icons, package `Icon-package_07312026`
  (<https://aws.amazon.com/architecture/icons/>), the 64px Architecture Service icons.
- Naming: `Arch_Amazon-Simple-Queue-Service_64.svg` → `aws/simple-queue-service`.
- At render time the square category background is removed and its color becomes the panel color.
- Terms: AWS permits customers and partners to use these icons to create architecture diagrams.
  The icons remain AWS trademarks; see the usage guidelines in the icon package.

## cncf/

- Source: <https://github.com/cncf/artwork> at `64e9b173afa1ce482702ffa85d3f6cf60b49835a`,
  `projects/<project>/icon/color/<project>-icon-color.svg` (or the first color icon when absent).
- Naming: `cncf/<project>`. Default panel color is white.
- Logos over 200 KB (embedded raster images) are skipped: atlantis, hive-commons, kubestellar,
  networkservicemesh and paralus.
- Terms: see `cncf/LICENSE.md` — use is subject to the Linux Foundation trademark usage
  guidelines, and must not imply sponsorship or endorsement by the Linux Foundation or its projects.
