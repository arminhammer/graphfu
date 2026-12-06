Feature: Subgraphs
  A subgraph is a container, nested as written, and a node stands in the subgraph it is listed in.

  Scenario: Titles and IDs
    Given the diagram:
      """
      flowchart TB
        subgraph one
          a
        end
        subgraph two [Second one]
          b
        end
        subgraph "A third one"
          c
        end
        subgraph four["Fourth"]
          d
        end
      """
    When the diagram is drawn
    Then the subgraph "one" is titled "one"
    And the subgraph "two" is titled "Second one"
    And the subgraph "A_third_one" is titled "A third one"
    And the subgraph "four" is titled "Fourth"
    And "a" is inside "one"
    And "b" is inside "two"
    And "c" is inside "A_third_one"
    And "d" is inside "four"

  Scenario: Nesting
    Given the diagram:
      """
      flowchart LR
        top
        subgraph outer
          x
          subgraph inner
            y --> z
          end
          x --> y
        end
        top --> x
      """
    When the diagram is drawn
    Then there are 4 nodes, 2 subgraphs and 3 edges
    And "top" is not inside any subgraph
    And "x" is inside "outer"
    And "inner" is inside "outer"
    And "y" is inside "inner"
    And "z" is inside "inner"

  Scenario: A node first used outside a subgraph and then listed in it is inside it
    Given the diagram:
      """
      flowchart LR
        a --> b
        subgraph s
          b
        end
      """
    When the diagram is drawn
    Then "a" is not inside any subgraph
    And "b" is inside "s"

  Scenario: Subgraphs have their own direction
    Given the diagram:
      """
      flowchart LR
        subgraph s
          direction TB
          a --> b
        end
        s --> c
      """
    When the diagram is drawn
    Then the diagram flows right
    And the subgraph "s" flows down

  Scenario: A link may end at a subgraph, whether it comes before or after
    Given the diagram:
      """
      flowchart LR
        a --> later
        subgraph later
          b
        end
        later --> c
      """
    When the diagram is drawn
    Then there are 3 nodes, 1 subgraphs and 2 edges
    And there is an edge from "a" to "later"
    And there is an edge from "later" to "c"

  Scenario: Subgraphs in the Markdown of a README are drawn like any other
    Given the diagram:
      """
      # Architecture

      Some text.

      ```mermaid
      flowchart LR
        subgraph web
          ui --> api
        end
        api --> db[(Store)]
      ```

      ```mermaid
      flowchart LR
        ignored --> second
      ```
      """
    When the diagram is drawn
    Then there are 3 nodes, 1 subgraphs and 2 edges
    And "db" is a cylinder
