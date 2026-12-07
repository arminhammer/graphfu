Feature: Errors
  A diagram that cannot be read says where.

  Scenario: Other diagram types are not drawn yet
    Given the diagram:
      """
      sequenceDiagram
        Alice->>Bob: Hi
      """
    When the diagram is drawn
    Then reading fails because of "sequenceDiagram"

  Scenario: Nothing to draw
    Given the diagram:
      """
      %% only a comment
      """
    When the diagram is drawn
    Then reading fails because of "empty"

  Scenario: A label that is not closed
    Given the diagram:
      """
      flowchart LR
        a --> b
        c[open --> d
      """
    When the diagram is drawn
    Then reading fails at line 3, column 4

  Scenario: A link without a node after it
    Given the diagram:
      """
      flowchart LR
        a --> b
        b -->
      """
    When the diagram is drawn
    Then reading fails at line 3, column 8

  Scenario: A column counts from the start of the line, also after a semicolon
    Given the diagram:
      """
      flowchart LR
        a --> b; b -> c
      """
    When the diagram is drawn
    Then reading fails at line 2, column 15

  Scenario: end without subgraph
    Given the diagram:
      """
      flowchart LR
        a --> b
        end
      """
    When the diagram is drawn
    Then reading fails at line 3, column 3
