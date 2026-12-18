@implemented
Feature: Every built-in icon is drawn exactly as recorded
  Each catalog shape, container shape and piece of artwork has a recorded fingerprint of its
  drawing. Any change to how an icon is drawn, down to one coordinate, fails here and names
  the icon. To accept a deliberate change, run with GRAPHFU_BLESS=1 and review the diff.

  Scenario: Catalog shapes
    When every catalog shape is drawn
    Then the drawings match "catalog.txt"

  Scenario: Container shapes
    When every container shape is drawn
    Then the drawings match "containers.txt"

  Scenario: Artwork on its default body
    When every built-in artwork is drawn on its default body
    Then the drawings match "artwork.txt"
