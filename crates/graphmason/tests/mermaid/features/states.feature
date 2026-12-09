Feature: State diagrams
  `stateDiagram-v2` diagrams are states and the transitions between them. A composite state is a
  container, `[*]` is a start or end state of the scope it is written in, and concurrent
  regions are containers of their own.

  Scenario: Transitions, with text, and start and end states
    Given the diagram:
      """
      stateDiagram-v2
          [*] --> Idle
          Idle --> Running : start
          Running --> Idle: stop
          Running --> [*]
      """
    When the diagram is drawn
    Then there are 4 nodes, 0 subgraphs and 4 edges
    And "Idle" is a rounded
    And "start_root" is a circle
    And "end_root" is a circle
    And "end_root" has a double border
    And there is an edge from "start_root" to "Idle"
    And the edge from "Idle" to "Running" is labeled "start"
    And the edge from "Running" to "Idle" is labeled "stop"
    And there is an edge from "Running" to "end_root"
    And the edge from "Idle" to "Running" is directed

  Scenario: Titles and descriptions
    Given the diagram:
      """
      stateDiagram-v2
          state "Waiting for input" as Wait
          Wait --> Done
          Done : All finished
          Done : really
          Other: described before it is used
          Other --> Wait
      """
    When the diagram is drawn
    Then "Wait" is labeled "Waiting for input"
    And "Done" is labeled "Done|All finished|really"
    And "Other" is labeled "Other|described before it is used"

  Scenario: Composite states hold their states, each with its own start and end
    Given the diagram:
      """
      stateDiagram-v2
          [*] --> First
          First --> Second
          state First {
              [*] --> a
              a --> b
              b --> [*]
              state Deep {
                  [*] --> c
              }
          }
          Second --> [*]
      """
    When the diagram is drawn
    Then there are 9 nodes, 2 subgraphs and 7 edges
    And "a" is inside "First"
    And "First_start0" is inside "First"
    And "First_end0" is inside "First"
    And "Deep" is inside "First"
    And "c" is inside "Deep"
    And "Deep_start0" is inside "Deep"
    And "start_root" is not inside any subgraph
    And "Second" is not inside any subgraph
    And there is an edge from "start_root" to "First"
    And there is an edge from "First" to "Second"

  Scenario: A transition may end at a composite state declared later
    Given the diagram:
      """
      stateDiagram-v2
          Idle --> Busy
          state Busy {
              working
          }
      """
    When the diagram is drawn
    Then there are 2 nodes, 1 subgraphs and 1 edges
    And there is an edge from "Idle" to "Busy"

  Scenario: Concurrent regions are containers of their own
    Given the diagram:
      """
      stateDiagram-v2
          state Active {
              [*] --> Numlock
              Numlock --> Off
              --
              [*] --> Capslock
              Capslock --> Off2
          }
      """
    When the diagram is drawn
    Then there are 6 nodes, 3 subgraphs and 4 edges
    And "Numlock" is inside "Active_region0"
    And "Capslock" is inside "Active_region1"
    And "Active_region0" is inside "Active"
    And "Active_start0" is inside "Active_region0"
    And "Active_start1" is inside "Active_region1"

  Scenario: Choices, forks and joins
    Given the diagram:
      """
      stateDiagram-v2
          state check <<choice>>
          state split <<fork>>
          state merge <<join>>
          [*] --> check
          check --> split : yes
          check --> [*] : no
          split --> a
          split --> b
          a --> merge
          b --> merge
      """
    When the diagram is drawn
    Then "check" is a diamond
    And "split" is a rectangle
    And "merge" is a rectangle
    And "check" is labeled ""
    And the edge from "check" to "split" is labeled "yes"

  Scenario: Notes are drawn beside their state, inside its container
    Given the diagram:
      """
      stateDiagram-v2
          state Box {
              inner
              note left of inner : inside
          }
          outer
          note right of outer
              Two lines
              of text
          end note
      """
    When the diagram is drawn
    Then "note1" is labeled "inside"
    And "note1" is inside "Box"
    And "note2" is labeled "Two lines|of text"
    And "note2" is not inside any subgraph
    And "note2" is a callout
    And there is an edge from "outer" to "note2"
    And there is an edge from "note1" to "inner"
    And the edge from "outer" to "note2" is undirected
    And the edge from "outer" to "note2" is dotted

  Scenario: A note on a composite state is beside it
    Given the diagram:
      """
      stateDiagram-v2
          state Outer {
              state Inner {
                  a
              }
              note right of Inner : about Inner
          }
          note left of Outer : about Outer
      """
    When the diagram is laid out
    Then "note1" is inside "Outer"
    And "note2" is not inside any subgraph
    And there is an edge from "Inner" to "note1"
    And there is an edge from "note2" to "Outer"
    And every node and edge is placed

  Scenario: A composite state may be written on one line
    Given the diagram:
      """
      stateDiagram-v2
          state Small { a --> b }
          state Open { c --> d
              d --> c
          }
          state Empty {}
      """
    When the diagram is drawn
    Then "a" is inside "Small"
    And "b" is inside "Small"
    And "c" is inside "Open"
    And there is an edge from "d" to "c"
    And the subgraph "Empty" is titled "Empty"

  Scenario: Direction, at the top and in a composite state
    Given the diagram:
      """
      stateDiagram-v2
          direction LR
          state Box {
              direction TB
              a --> b
          }
      """
    When the diagram is drawn
    Then the diagram flows right
    And the subgraph "Box" flows down

  Scenario: Classes and styles
    Given the diagram:
      """
      stateDiagram-v2
          classDef bad fill:#f00,color:white
          Ok --> Broken:::bad
          class Ok good
          classDef good fill:#0f0
          style Ok stroke:#000
      """
    When the diagram is drawn
    Then "Broken" has the fill "#f00"
    And "Broken" has the color "white"
    And "Ok" has the fill "#0f0"
    And "Ok" has the stroke "#000"

  Scenario: The older header and a Markdown fence work too
    Given the diagram:
      """
      ```mermaid
      stateDiagram
          [*] --> Still
      ```
      """
    When the diagram is drawn
    Then there are 2 nodes, 0 subgraphs and 1 edges

  Scenario Outline: Mistakes are reported where they are
    Given the diagram:
      """
      stateDiagram-v2
          a --> b
          <line>
      """
    When the diagram is drawn
    Then reading fails at line 3, column <column>

    Examples:
      | line                       | column |
      | }                          | 5      |
      | --                         | 5      |
      | state "no end as x         | 23     |
      | state "Title" x            | 19     |
      | state x <<odd>>            | 20     |
      | a -> b                     | 7      |
      | note above x : hi          | 10     |
      | direction sideways         | 15     |

  Scenario Outline: State diagrams are laid out completely
    Given the fixture "<fixture>"
    When the diagram is laid out
    Then every node and edge is placed

    Examples:
      | fixture      |
      | traffic.mmd  |
