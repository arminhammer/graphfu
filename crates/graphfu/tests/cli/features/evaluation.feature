Feature: Generating, rendering, scoring and comparing diagrams from the command line

  Scenario: Generate, render, analyze and benchmark a small corpus
    When I run graphfu generate -o c -n 2 -s 7 --tiers tiny,small --variants dagre,elk_layered --formats svg,png --no-structured-shapes --no-grid-containers --theme-mode default-only --sketch-rate 0
    Then it succeeds
    And it prints "corpus: 2 diagrams"
    When I run graphfu render -m c/manifest.json --only-variants dagre --only-formats svg -j 1 --strict
    Then it succeeds
    When I run graphfu analyze -m c/manifest.json --mode generic --direction right --target-ar 1.5 -o reports.json
    Then it succeeds
    And it prints "score"
    And the file "reports.json" contains "overall_score"
    When I run graphfu analyze c/svgs --json
    Then it succeeds
    And it prints "overall_score"
    When I run graphfu benchmark -m c/manifest.json -p none --save-svgs saved -o bench.json
    Then it succeeds
    And it prints "compare.html"
    And the file "saved/compare.html" contains "<html"
    And the file "bench.json" contains "mean_score"
    When I run graphfu benchmark -m c/manifest.json -p none --no-save --json
    Then it succeeds
    And it prints "datasets"

  Scenario: The all-in-one run survives failing renders when told to
    Given a program "d2" containing
      """
      #!/bin/sh
      case "$*" in *version*) echo 0.11.0 ;; *) exit 1 ;; esac
      """
    When I run graphfu corpus -o c -n 1 --tiers tiny --variants dagre --formats svg --d2-bin ./d2 --ignore-failures --no-analyze -j 1 --timeout-secs 5
    Then it succeeds
    And it prints "failed=1"
    When I run graphfu corpus -o s -n 1 --tiers tiny --variants dagre --formats svg --d2-bin ./d2 --strict
    Then it fails saying "failed"

  Scenario: A renderer that cannot run is named
    When I run graphfu corpus -o c -n 1 --d2-bin false
    Then it fails saying "failed to execute D2 binary"

  Scenario: The TALA presets are benchmarked
    When I run graphfu benchmark -m none.json -p {repo}/tests/fixtures/tala-layouts --save-svgs out
    Then it succeeds
    And the file "out/compare.html" contains "tala"
    When I run graphfu preference-sheet --root . --out sheet.html
    Then it fails saying "no candidate renders"

  Scenario: There is nothing to benchmark
    When I run graphfu benchmark -m none.json -p none
    Then it fails saying "no benchmark inputs found"

  Scenario: There is nothing to analyze
    Given a file "empty/readme.txt" containing
      """
      nothing
      """
    When I run graphfu analyze empty
    Then it fails saying "no .svg files found"
    When I run graphfu analyze missing.svg
    Then it fails saying "path not found"

  Scenario: A preference sheet and the score's agreement with it
    Given a file "out/corpus/0001_graphfu_engine.svg" containing
      """
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="1" y="1" width="20" height="20"/></svg>
      """
    And a file "examples/svgs/0001_dagre.svg" containing
      """
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="1" y="1" width="20" height="20"/><rect x="5" y="5" width="20" height="20"/></svg>
      """
    When I run graphfu preference-sheet --root . --out sheet/index.html --prefs-dir prefs
    Then it succeeds
    And it prints "with 1 pairs"
    And the file "sheet/index.html" contains "0001_dagre"
    Given a file "prefs/preferences.json" containing
      """
      {"preferences": [
        {"a": "../out/corpus/0001_graphfu_engine.svg", "b": "../examples/svgs/0001_dagre.svg", "winner": "b", "note": "why"},
        {"a": "../out/corpus/0001_graphfu_engine.svg", "b": "../examples/svgs/0001_dagre.svg", "winner": "tie", "note": ""}
      ]}
      """
    When I run graphfu calibrate prefs/preferences.json
    Then it succeeds
    And it prints "scorer agrees with the human"
    When I run graphfu calibrate prefs/preferences.json --json
    Then it succeeds
    And it prints "agreement"
