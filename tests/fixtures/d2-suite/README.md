# D2 end-to-end corpus

Inputs from D2's end-to-end tests with the dagre, ELK and TALA results D2 stored for them.
`mise run d2-suite` compares `graphfu` with them; the report is `out/d2-suite/index.html`.

- Upstream: <https://github.com/d2lang/d2>, tag `v0.10.0`
  (`b463ea5d47272f4da6e1e08012dbb15a6a4dbcde`). D2 removed these tests from later releases,
  so this is a fixed snapshot.
- License: MPL-2.0 ([LICENSE](LICENSE)), not this repository's Apache-2.0. See
  [NOTICE.txt](NOTICE.txt); the real-world diagrams have their own licenses
  ([REAL_WORLD.md](REAL_WORLD.md), [real_world_licenses](real_world_licenses)).
- `cases/<group>/<case>/`: `input.d2`, and per engine `<engine>.json` (D2's `board.exp.json`,
  minified) and `<engine>.svg` (its `sketch.exp.svg`, unchanged). Cases with no stored result
  were left out.
- `graphfu-baseline.tsv` is ours: `D2_SUITE_ACCEPT=1 mise run d2-suite` rewrites it.

## How it was generated

In a checkout of the tag, apply [dump.patch](dump.patch) and run
`DUMP_DIR=$PWD/../dump go test ./e2etests -run '^TestE2E$' -count=1`. It writes each test's input
without laying anything out.

## Reading the numbers

Measurements use boxes and routes only, not labels. The engines size text differently, so compare
lengths and areas with care.
