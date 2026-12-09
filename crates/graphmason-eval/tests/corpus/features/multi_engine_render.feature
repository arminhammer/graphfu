Feature: Multi-engine SVG and PNG rendering and manifest replay
  As a graph layout researcher
  I want `render` to execute `manifest.json` jobs across all layout engines and formats
  So that I get corresponding SVGs, PNGs, dimensions, timings, and failure diagnostics

  @implemented
  Scenario: Two-stage generate then render populates SVGs and PNGs and updates manifest
    Given an empty temporary workspace
    When I generate a corpus with seed 42 and count 3
    And I render the manifest using a mock D2 runner
    Then the manifest records d2_version "v0.10.1-mock"
    And all 42 render entries have status "ok" with format metadata
    And every referenced output file exists under its format directory

  @implemented
  Scenario: Partial render filtering renders only selected diagram IDs, variants, and formats
    Given an empty temporary workspace
    When I generate a corpus with seed 42 and count 3
    And I render the manifest with mock runner filtered to ids "0002", variants "dagre,tala", and formats "png"
    Then only 2 render entries have status "ok" in format "png"
    And the remaining 40 render entries keep status "pending"
    And no "svgs/" directory exists yet

  @implemented
  Scenario: Render failure on one variant is recorded without aborting remaining variants
    Given an empty temporary workspace
    When I generate a corpus with seed 42 and count 2
    And I render the manifest with a mock runner failing on variant "tala" under ignore-failures
    Then all "tala" render entries have status "failed" with error details
    And all other 24 render entries have status "ok"

  @implemented
  Scenario: Default fail-on-core policy tolerates tree-only ELK failures and rejects core engine failures
    Given an empty temporary workspace
    When I generate a corpus with seed 42 and count 2
    And I render the manifest with a mock runner failing on variant "elk_radial" under default policy
    Then all "elk_radial" render entries have status "failed" with error details
    And all other 24 render entries have status "ok"
    When I render the manifest with a mock runner failing on variant "tala" under default policy
    Then the render fails with a core failure error

  @implemented
  Scenario: Render pipeline persists SVG layout_metrics inside manifest.json automatically
    Given an empty temporary workspace
    When I run the corpus pipeline on 1 small diagram for "dagre" in "svg,png" with automatic SVG analysis
    Then manifest.json has layout_metrics populated on the "ok" SVG render and omitted on the PNG render

  @implemented
  Scenario: Manifest layout_metrics can be skipped during render and backfilled without re-running d2
    Given an empty temporary workspace
    When I render 1 diagram with a failing tree-only variant and automatic SVG analysis disabled
    Then manifest.json has no layout_metrics on any render entry
    When I backfill layout_metrics via analyze_manifest on manifest.json
    Then manifest.json has layout_metrics on every "ok" SVG render and none on PNG or failed renders
