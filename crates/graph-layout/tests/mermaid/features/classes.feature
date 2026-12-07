Feature: Class diagrams
  `classDiagram` diagrams are classes, drawn as boxes with their annotation, attributes and
  methods, and the relationships between them. A relationship is an edge from the class that
  depends to the one it depends on, with the head Mermaid draws at the other end.

  Scenario: Classes with members in a block, and set apart by a line
    Given the diagram:
      """
      classDiagram
          class Animal {
              <<abstract>>
              +String name
              -int age
              +eat() void
              +move(int distance)$
          }
          class Empty
      """
    When the diagram is drawn
    Then there are 2 nodes, 0 subgraphs and 0 edges
    And "Animal" is a class
    And "Animal" lists "«abstract» / +String name / -int age / --- / +eat() void / +move(int distance)$"
    And "Empty" is a rectangle
    And "Empty" has no rows

  Scenario: A block of members may be written on one line
    Given the diagram:
      """
      classDiagram
          class Point { +int x }
          class Empty {}
          class Open { <<interface>>
              +go()
          }
      """
    When the diagram is drawn
    Then "Point" lists "+int x"
    And "Empty" has no rows
    And "Open" lists "«interface» / +go()"

  Scenario: Members written one at a time, and annotations
    Given the diagram:
      """
      classDiagram
          Animal : +int legs
          Animal : +run() bool
          <<interface>> Shape
          Shape : +area() double
      """
    When the diagram is drawn
    Then "Animal" lists "+int legs / --- / +run() bool"
    And "Shape" lists "«interface» / +area() double"

  Scenario: Generics and labels
    Given the diagram:
      """
      classDiagram
          class List~T~ {
              +add(T item) bool
              +get() Map~String,T~
          }
          class Pair["A pair"]
          class `Odd name`
          List~T~ --> Pair
      """
    When the diagram is drawn
    Then "List" is labeled "List<T>"
    And "List" lists "+add(T item) bool / +get() Map<String,T>"
    And "Pair" is labeled "A pair"
    And "Odd_name" is labeled "Odd name"

  Scenario Outline: Every kind of relationship
    Given the diagram:
      """
      classDiagram
          A <arrow> B
      """
    When the diagram is drawn
    Then the edge from "<source>" to "<target>" ends in a <head>
    And the edge from "<source>" to "<target>" is <line>

    Examples:
      | arrow  | source | target | head          | line   |
      | <\|--  | B      | A      | triangle      | solid  |
      | --\|>  | A      | B      | triangle      | solid  |
      | <\|..  | B      | A      | triangle      | dotted |
      | ..\|>  | A      | B      | triangle      | dotted |
      | *--    | B      | A      | diamondfilled | solid  |
      | --*    | A      | B      | diamondfilled | solid  |
      | o--    | B      | A      | diamond       | solid  |
      | --o    | A      | B      | diamond       | solid  |
      | -->    | A      | B      | open          | solid  |
      | <--    | B      | A      | open          | solid  |
      | ..>    | A      | B      | open          | dotted |
      | <..    | B      | A      | open          | dotted |
      | ()--   | B      | A      | circle        | solid  |
      | --()   | A      | B      | circle        | solid  |

  Scenario: Plain links have no head, and may have text and cardinalities
    Given the diagram:
      """
      classDiagram
          A -- B
          C .. D : weak
          E "1" --> "many" F : owns
          G "1" *-- H
          I <|--|> J
      """
    When the diagram is drawn
    Then the edge from "A" to "B" is undirected
    And the edge from "C" to "D" is undirected
    And the edge from "C" to "D" is dotted
    And the edge from "C" to "D" is labeled "weak"
    And the edge from "E" to "F" is labeled "owns|1 : many"
    And the edge from "H" to "G" is labeled "1"
    And the edge from "I" to "J" is bidirectional

  Scenario: Classes are made by their relationships
    Given the diagram:
      """
      classDiagram
          Vehicle <|-- Car
          Car *-- Wheel : has
          Vehicle : +int speed
      """
    When the diagram is drawn
    Then there are 3 nodes, 0 subgraphs and 2 edges
    And "Vehicle" is a class
    And "Car" is a rectangle

  Scenario: Namespaces are containers
    Given the diagram:
      """
      classDiagram
          namespace Zoo {
              class Keeper
              class Cage {
                  +int size
              }
          }
          Keeper --> Cage
          Visitor --> Keeper
      """
    When the diagram is drawn
    Then there are 3 nodes, 1 subgraphs and 2 edges
    And the subgraph "Zoo" is titled "Zoo"
    And "Keeper" is inside "Zoo"
    And "Cage" is inside "Zoo"
    And "Visitor" is not inside any subgraph
    And "Cage" lists "+int size"

  Scenario: Notes
    Given the diagram:
      """
      classDiagram
          class A
          note "free standing"
          note for A "about A"
      """
    When the diagram is drawn
    Then "note1" is labeled "free standing"
    And "note2" is labeled "about A"
    And "note2" is a callout
    And there is an edge from "note2" to "A"
    And the edge from "note2" to "A" is undirected
    And there are 3 nodes, 0 subgraphs and 1 edges

  Scenario: Direction, classes and styles
    Given the diagram:
      """
      classDiagram
          direction RL
          class A:::hot
          class B
          class C
          classDef hot fill:#f96,stroke:#333
          cssClass "B,C" cool
          classDef cool fill:#69f
          style C stroke:#000
      """
    When the diagram is drawn
    Then the diagram flows left
    And "A" has the fill "#f96"
    And "B" has the fill "#69f"
    And "C" has the fill "#69f"
    And "C" has the stroke "#000"

  Scenario: What only matters in a browser is skipped, and said
    Given the diagram:
      """
      classDiagram
          class A
          click A href "https://example.com"
      """
    When the diagram is drawn
    Then there is a warning about "click"

  Scenario: A Markdown fence works too
    Given the diagram:
      """
      ```mermaid
      classDiagram-v2
          A <|-- B
      ```
      """
    When the diagram is drawn
    Then there are 2 nodes, 0 subgraphs and 1 edges

  Scenario Outline: Mistakes are reported where they are
    Given the diagram:
      """
      classDiagram
          class A
          <line>
      """
    When the diagram is drawn
    Then reading fails at line 3, column <column>

    Examples:
      | line                | column |
      | }                   | 5      |
      | A <\|-- : x         | 12     |
      | A => B              | 7      |
      | A "1 --> B          | 15     |
      | class               | 10     |
      | <<open B            | 13     |
      | note "open          | 15     |
      | direction nowhere   | 15     |

  Scenario Outline: Class diagrams are laid out completely
    Given the fixture "<fixture>"
    When the diagram is laid out
    Then every node and edge is placed
    And no edge label overlaps a node

    Examples:
      | fixture  |
      | zoo.mmd  |
