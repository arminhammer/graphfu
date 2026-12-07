Feature: Diagrams people write
  Whole diagrams, as `.mmd` files or inside Markdown, are drawn and laid out completely.

  Scenario Outline: <fixture> is laid out
    Given the fixture "<fixture>"
    When the diagram is laid out
    Then every node and edge is placed
    And no edge label overlaps a node

    Examples:
      | fixture            |
      | ci-pipeline.mmd    |
      | decisions.mmd      |
      | nested.mmd         |
      | architecture.md    |
      | stack.mmd          |
      | traffic.mmd        |
      | shop.mmd           |
      | zoo.mmd            |
