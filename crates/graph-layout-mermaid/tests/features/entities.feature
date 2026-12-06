Feature: Entity-relationship diagrams
  `erDiagram` diagrams are entities, drawn as tables when they have attributes, and the
  relationships between them, labeled with their text and cardinalities.

  Scenario: Relationships and what they say
    Given the diagram:
      """
      erDiagram
          CUSTOMER ||--o{ ORDER : places
          ORDER ||--|{ LINE_ITEM : contains
          ORDER }o..o| PRODUCT : "may include"
          CUSTOMER }|--|| ACCOUNT
      """
    When the diagram is drawn
    Then there are 5 nodes, 0 subgraphs and 4 edges
    And the edge from "CUSTOMER" to "ORDER" is labeled "places|1 : 0..*"
    And the edge from "ORDER" to "LINE_ITEM" is labeled "contains|1 : 1..*"
    And the edge from "ORDER" to "PRODUCT" is labeled "may include|0..* : 0..1"
    And the edge from "CUSTOMER" to "ACCOUNT" is labeled "1..* : 1"
    And the edge from "CUSTOMER" to "ORDER" is undirected
    And the edge from "CUSTOMER" to "ORDER" is solid
    And the edge from "ORDER" to "PRODUCT" is dotted
    And "CUSTOMER" is a rectangle

  Scenario Outline: Every crow's foot
    Given the diagram:
      """
      erDiagram
          A <left>--<right> B : r
      """
    When the diagram is drawn
    Then the edge from "A" to "B" is labeled "r|<counts>"

    Examples:
      | left | right | counts    |
      | \|\| | \|\|  | 1 : 1     |
      | \|o  | o\|   | 0..1 : 0..1 |
      | }o   | o{    | 0..* : 0..* |
      | }\|  | \|{   | 1..* : 1..* |
      | \|\| | o{    | 1 : 0..*  |
      | }o   | \|\|  | 0..* : 1  |

  Scenario Outline: Cardinalities in words
    Given the diagram:
      """
      erDiagram
          A <left> <line> <right> B : r
      """
    When the diagram is drawn
    Then the edge from "A" to "B" is labeled "r|<counts>"
    And the edge from "A" to "B" is <stroke>

    Examples:
      | left         | line          | right        | counts      | stroke |
      | one or more  | to            | zero or more | 1..* : 0..* | solid  |
      | only one     | optionally to | zero or one  | 1 : 0..1    | dotted |
      | exactly one  | to            | one or many  | 1 : 1..*    | solid  |
      | one          | to            | many(0)      | 1 : 0..*    | solid  |
      | 1            | to            | 1+           | 1 : 1..*    | solid  |
      | one or zero  | to            | zero or many | 0..1 : 0..* | solid  |
      | 0+           | to            | many(1)      | 0..* : 1..* | solid  |

  Scenario: Words and crow's feet mix
    Given the diagram:
      """
      erDiagram
          CUSTOMER only one--o{ ORDER : places
          ORDER ||--one or more LINE : has
      """
    When the diagram is drawn
    Then the edge from "CUSTOMER" to "ORDER" is labeled "places|1 : 0..*"
    And the edge from "ORDER" to "LINE" is labeled "has|1 : 1..*"

  Scenario: Entities with attributes are tables
    Given the diagram:
      """
      erDiagram
          CUSTOMER {
              string name
              string email UK "work address"
              int id PK
              int account FK
              int both PK, FK
              varchar(255) address
          }
          ORDER {
          }
          CUSTOMER ||--o{ ORDER : places
      """
    When the diagram is drawn
    Then "CUSTOMER" is a sqltable
    And "CUSTOMER" has 6 rows
    And "CUSTOMER" contains the row "name: string"
    And "CUSTOMER" contains the row "email: string [UK]"
    And "CUSTOMER" contains the row "id: int [PK]"
    And "CUSTOMER" contains the row "both: int [PK, FK]"
    And "CUSTOMER" contains the row "address: varchar(255)"
    And "ORDER" is a rectangle

  Scenario: Aliases and quoted names
    Given the diagram:
      """
      erDiagram
          p[Person] {
              string name
          }
          "Line Item" ||--o{ p : "bought by"
          a["The account"]
      """
    When the diagram is drawn
    Then "p" is labeled "Person"
    And "Line_Item" is labeled "Line Item"
    And "a" is labeled "The account"
    And there is an edge from "Line_Item" to "p"

  Scenario: Hyphens in names, comments and direction
    Given the diagram:
      """
      erDiagram
          direction LR
          %% a comment
          order-item }o--|| product-type : "is a"
      """
    When the diagram is drawn
    Then the diagram flows right
    And there is an edge from "order-item" to "product-type"

  Scenario: Front matter title and a Markdown fence
    Given the diagram:
      """
      ```mermaid
      ---
      title: Shop
      ---
      erDiagram
          A ||--|| B
      ```
      """
    When the diagram is drawn
    Then the title is "Shop"
    And there are 2 nodes, 0 subgraphs and 1 edges

  Scenario: What only matters in a browser is skipped, and said
    Given the diagram:
      """
      erDiagram
          A ||--|| B
          style A fill:#f9f
      """
    When the diagram is drawn
    Then there is a warning about "style"

  Scenario Outline: Mistakes are reported where they are
    Given the diagram:
      """
      erDiagram
          A ||--|| B
          <line>
      """
    When the diagram is drawn
    Then reading fails at line 3, column <column>

    Examples:
      | line                | column |
      | A \|\|-- B          | 11     |
      | A \|\|=\|\| B        | 9      |
      | A \|\|--\|x B        | 11     |
      | A \|\|--\|\| : x     | 14     |
      | A zero to one B     | 7      |
      | "A \|\|--\|\| B      | 16     |

  Scenario: An attribute needs a type and a name, and only known keys
    Given the diagram:
      """
      erDiagram
          A {
              onlytype
          }
      """
    When the diagram is drawn
    Then reading fails at line 3, column 17

  Scenario: Unknown keys are named
    Given the diagram:
      """
      erDiagram
          A {
              int id XX
          }
      """
    When the diagram is drawn
    Then reading fails because of "unknown key `XX`"

  Scenario Outline: ER diagrams are laid out completely
    Given the fixture "<fixture>"
    When the diagram is laid out
    Then every node and edge is placed

    Examples:
      | fixture  |
      | shop.mmd |
