# Embedded artwork

Flat SVG marks compiled into `graph-layout-iso` and selectable by ID, e.g.
`graph-layout icon aws/lambda cncf/argo -o stack.svg` or `"artwork": "cncf/prometheus"` in an icon
list. `graph-layout icon --list-artwork` prints every ID. Files are copied unmodified from upstream
by `mise run vendor-artwork`; `build.rs` indexes whatever is in these directories.

## aws/

- Source: AWS Architecture Icons, package `Icon-package_07312026`
  (<https://aws.amazon.com/architecture/icons/>), the 64px Architecture Service icons.
- Naming: `Arch_Amazon-Simple-Queue-Service_64.svg` → `aws/simple-queue-service`.
- At render time the square category background is removed and its color becomes the panel color.
- Also the four Elastic Load Balancing resource icons (`aws/application-load-balancer`,
  `aws/network-load-balancer`, `aws/gateway-load-balancer`, `aws/classic-load-balancer`). They have
  no background, so their glyph color becomes the panel color and the glyph is drawn white.
- Load balancers (any ID containing `load-balanc`) lie on top of a round blue-gray network
  appliance instead of a compute module, inked in slate (or in the `color` given). Any artwork can
  use it with `--shape network` or `"shape": "network"`; CNCF logos keep their own colors.
- S3 (`aws/simple-storage-service`, `-glacier`, `aws/s3-on-outposts`) sits on the front of an open
  bucket with hoops in the category color (or the `color` given). Any artwork can use it with
  `--shape bucket` or `"shape": "bucket"`.
- EBS, EFS, the FSx family and File Cache lie on top of a stack of three platters with gaps in the
  category color (or the `color` given). Any artwork can use it with `--shape disk-stack` or
  `"shape": "disk-stack"`.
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
