Feature: Styles
  Classes, `style` and `linkStyle` become the fill, stroke, text color, width and dash the
  engine draws with.

  Scenario: classDef, class and :::
    Given the diagram:
      """
      flowchart LR
        a:::hot --> b
        b --> c
        classDef hot fill:#f96,stroke:#333,stroke-width:4px,color:#fff
        classDef cool fill:#69f,stroke-dasharray:5 5
        class b,c cool
      """
    When the diagram is drawn
    Then "a" has the fill "#f96"
    And "a" has the stroke "#333"
    And "a" has the stroke-width "4"
    And "a" has the color "#fff"
    And "b" has the fill "#69f"
    And "c" has the dash "5"

  Scenario: The default class styles what has no class
    Given the diagram:
      """
      flowchart LR
        a --> b:::special
        classDef default fill:#eee
        classDef special fill:#fc0
      """
    When the diagram is drawn
    Then "a" has the fill "#eee"
    And "b" has the fill "#fc0"

  Scenario: style wins over classes, and colors keep their commas
    Given the diagram:
      """
      flowchart LR
        a:::c
        classDef c fill:#111
        style a fill:rgb(1,2,3),stroke:#f00
      """
    When the diagram is drawn
    Then "a" has the fill "rgb(1,2,3)"
    And "a" has the stroke "#f00"

  Scenario: Subgraphs take styles too
    Given the diagram:
      """
      flowchart LR
        subgraph s
          a
        end
        style s fill:#ddd,stroke:#999
      """
    When the diagram is drawn
    Then the subgraph "s" has the fill "#ddd"
    And the subgraph "s" has the stroke "#999"

  Scenario: linkStyle styles links by their number, or all of them
    Given the diagram:
      """
      flowchart LR
        a --> b --> c
        linkStyle 1 stroke:#f00,stroke-width:3px
      """
    When the diagram is drawn
    Then the edge from "b" to "c" has the stroke "#f00"
    And the edge from "b" to "c" has the stroke-width "3"

  Scenario: What only matters in a browser is skipped, and said
    Given the diagram:
      """
      flowchart LR
        a --> b
        click a "https://example.com" "tip"
        accTitle: An accessible title
      """
    When the diagram is drawn
    Then there is a warning about "click"
    And there are 2 nodes, 0 subgraphs and 1 edges
