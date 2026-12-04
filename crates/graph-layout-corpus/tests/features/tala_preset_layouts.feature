Feature: Vendored TALA real-world and positioning preset validation
  As a graph layout researcher
  I want the upstream d2-docs preset TALA diagrams and reference SVGs in the validation suite
  So that validation, local D2 compilation, and SVG layout analysis are verified against real-world fixtures

  @implemented
  Scenario: All vendored TALA real-world and positioning preset fixtures match their manifests
    Given the vendored tala-layouts fixture corpus
    When I load the real-world and positioning preset manifests
    Then the manifests contain 7 unique real-world fixtures with 21 renders and 11 positioning fixtures with 11 renders
    And every preset source, icon asset, and SVG matches its manifest byte count and viewBox

  @implemented
  Scenario: All 18 vendored TALA preset D2 sources pass d2 validate
    Given the vendored tala-layouts fixture corpus
    When I load the real-world and positioning preset manifests
    Then every vendored preset ".d2" source passes "d2 validate"

  @implemented
  Scenario: All 32 vendored preset SVGs are analyzed accurately in auto mode including classed D2 elements
    Given the vendored tala-layouts fixture corpus
    When I load the real-world and positioning preset manifests
    And I analyze all 32 vendored preset SVGs in auto mode
    Then every preset SVG report has dialect "d2", positive nodes and edges, bounded score, and valid GEG metrics
    And classed preset fixtures "leios_simulator", "friday-deploy", and "internet-jellyfish" detect at least 10 nodes and 10 edges

  @implemented
  Scenario: Representative real-world and positioning preset D2 sources compile cleanly with local D2
    Given the vendored tala-layouts fixture corpus
    And an empty temporary workspace
    When I compile representative vendored preset fixtures with local D2
    Then all compiled preset SVGs have valid viewBoxes and analyze cleanly as "d2" with positive nodes, edges, and valid GEG metrics

  @slow
  Scenario: All 18 vendored preset D2 sources compile cleanly with real D2 across their manifest engines
    Given the vendored tala-layouts fixture corpus
    And an empty temporary workspace
    When I compile all 32 vendored preset manifest entries with local D2
    Then all compiled preset SVGs have valid viewBoxes and analyze cleanly as "d2" with positive nodes, edges, and valid GEG metrics
