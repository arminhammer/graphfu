Feature: D2 CLI validation and multi-engine SVG and PNG output
  As a graph layout researcher
  I want generated D2 scripts to pass strict validation and compile across engines in SVG and PNG
  So that the corpus works cleanly across dagre, elk, and tala

  @implemented
  Scenario: Generated diagrams across all 5 tiers pass strict d2 validate
    Given an empty temporary workspace
    When I generate a corpus with seed 42 and count 5
    Then every generated ".d2" file passes "d2 validate --max-warnings 0"

  @implemented
  Scenario: All-in-one corpus run renders valid SVGs and PNGs across Tiny through Large tiers
    Given an empty temporary workspace
    When I run the all-in-one corpus pipeline with real D2 for seed 42, count 4, and tiers "tiny,small,medium,large"
    Then all core layout variants succeed across all 4 diagrams in both svg and png formats
    And every completed SVG exists under "svgs/" and contains an "<svg" root element with viewBox
    And every completed PNG exists under "pngs/" with valid PNG signature and dimensions within 8192
    And any failed renders are restricted to tree-only ELK variants with diagnostics
    And tree-only ELK variants each succeed on at least 1 diagram

  @implemented
  Scenario: Standalone PNG-only render on Stress tier auto-scales below D2 raster limit
    Given an empty temporary workspace
    When I run the all-in-one corpus pipeline with real D2 for seed 42, count 1, tiers "stress", variants "dagre", and formats "png"
    Then all 1 render entries have status "ok" with PNG dimensions within 8192
    And every completed PNG exists under "pngs/" with valid PNG signature and dimensions within 8192

  @slow
  Scenario: Full default 10-diagram corpus including Stress tier renders cleanly across core engines
    Given an empty temporary workspace
    When I run the all-in-one corpus pipeline with real D2 for default settings and seed 42
    Then the manifest contains 10 diagrams
    And all core layout variants succeed across all 10 diagrams in both svg and png formats
    And every completed SVG exists under "svgs/" and contains an "<svg" root element with viewBox
    And every completed PNG exists under "pngs/" with valid PNG signature and dimensions within 8192
    And any failed renders are restricted to tree-only ELK variants with diagnostics
    And tree-only ELK variants each succeed on at least 1 diagram
