Feature: Deterministic D2 corpus generation
  As a graph layout researcher
  I want to generate a deterministic, representative corpus of D2 diagrams
  So that I can benchmark and compare layout engines reliably

  @implemented
  Scenario: Default corpus generates 10 diagrams spanning Tiny through Stress tiers
    Given an empty temporary workspace
    When I generate a corpus with default settings and seed 42
    Then the manifest contains 10 diagrams
    And the diagrams span tiers from tiny to stress in non-decreasing complexity order
    And every diagram file exists under "diagrams/"
    And neither "svgs/" nor "pngs/" directory exists yet
    And every diagram has 14 pending render entries
    And the corpus includes nested containers, edge labels, colors, and structured shapes

  @implemented
  Scenario: Corpus generation is deterministic for a fixed seed and varies for different seeds
    Given two empty temporary workspaces A and B
    When I generate a corpus in A with seed 42 and count 5
    And I generate a corpus in B with seed 42 and count 5
    Then the generated ".d2" files and "manifest.json" in A and B are byte-identical
    When I generate a corpus in B with seed 99 and count 5
    Then the generated ".d2" files in A and B differ

  @implemented
  Scenario: Corpus generation respects configurable count, tiers, variants, formats, and feature exclusions
    Given an empty temporary workspace
    When I generate a corpus with seed 7, count 4, tiers "small,medium", variants "dagre,elk_layered", formats "png", and structured shapes excluded
    Then the manifest contains 4 diagrams
    And all diagrams belong to tiers "small,medium"
    And every diagram has exactly 2 planned render entries for "dagre,elk_layered" in format "png"
    And no diagram uses structured shapes
