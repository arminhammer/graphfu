Feature: Flowcharts
  A flowchart is read for what it says (what connects to what, what is inside which subgraph,
  which way it flows and how it is styled); the engine does the layout.

  Scenario: Shapes
    Given the diagram:
      """
      flowchart TD
        a[Rectangle] --> b(Rounded)
        b --> c{Decision}
        c --> d[(Database)]
        c --> e((Circle))
        c --> f{{Hexagon}}
        c --> g[/Slanted/]
        c --> h>Flag]
        c --> i[[Subroutine]]
        c --> j(((Double)))
        c --> k([Stadium])
      """
    When the diagram is drawn
    Then "a" is a rectangle
    And "b" is a rounded
    And "c" is a diamond
    And "d" is a cylinder
    And "e" is a circle
    And "f" is a hexagon
    And "g" is a parallelogram
    And "h" is a callout
    And "i" is a rectangle
    And "i" has a double border
    And "j" is a circle
    And "j" has a double border
    And "k" is a rounded
    And "d" is labeled "Database"

  Scenario: A node is its ID until it is given a label, and keeps the last label it was given
    Given the diagram:
      """
      graph LR
        a --> b
        b[Beta]
        a[Alpha] --> c
      """
    When the diagram is drawn
    Then "a" is labeled "Alpha"
    And "b" is labeled "Beta"
    And "c" is labeled "c"
    And there are 3 nodes, 0 subgraphs and 2 edges

  Scenario: Labels may be quoted, broken into lines and use entities
    Given the diagram:
      """
      flowchart TD
        a["Say (hi) <br/>there"] --> b["Tom #amp; Jerry #35;1"]
        b --> c[Plain<br>text]
      """
    When the diagram is drawn
    Then "a" is labeled "Say (hi) |there"
    And "b" is labeled "Tom & Jerry #1"
    And "c" is labeled "Plain|text"

  Scenario Outline: The direction is the one in the header
    Given the diagram:
      """
      <header>
        a --> b
      """
    When the diagram is drawn
    Then the diagram flows <direction>

    Examples:
      | header           | direction |
      | graph            | down      |
      | graph TD         | down      |
      | flowchart TB     | down      |
      | flowchart LR     | right     |
      | flowchart RL     | left      |
      | flowchart BT     | up        |

  Scenario: Front matter gives the title, and comments and semicolons are not drawn
    Given the diagram:
      """
      ---
      title: Order flow
      ---
      %% a comment
      flowchart LR;
        a --> b; b --> c
        %%{init: {"theme": "dark"}}%%
      """
    When the diagram is drawn
    Then the title is "Order flow"
    And there are 3 nodes, 0 subgraphs and 2 edges

  Scenario: A semicolon inside a quoted label is text
    Given the diagram:
      """
      flowchart LR
        a["one; two"] --> b
      """
    When the diagram is drawn
    Then "a" is labeled "one; two"

  Scenario: Shapes and labels in `@{ … }` attributes
    Given the diagram:
      """
      flowchart LR
          db@{ shape: cyl, label: "Orders, by day" }
          doc@{ shape: docs }
          sub@{ shape: subproc }
          start@{ shape: sm-circ }
          q[Question]@{ shape: diamond }
          s3@{ icon: "aws:s3", label: "Bucket" }
          db --> doc
          odd@{ shape: wobbly }
          fa@{ icon: "fa:user" }
      """
    When the diagram is drawn
    Then "db" is a cylinder
    And "db" is labeled "Orders, by day"
    And "doc" is a document
    And "sub" has a double border
    And "start" is a circle
    And "q" is a diamond
    And "q" is labeled "Question"
    And "s3" is drawn as "aws/simple-storage-service"
    And "s3" is labeled "Bucket"
    And there is an edge from "db" to "doc"
    And "odd" is a rectangle
    And there is a warning about "wobbly"
    And there is a warning about "fa:user"

  Scenario: Subroutines and double circles are drawn with two outlines
    Given the diagram:
      """
      flowchart LR
        plain[Plain] --> sub[[Subroutine]] --> dbl(((Double)))
      """
    When the diagram is laid out
    Then "plain" is drawn with 1 outline
    And "sub" is drawn with 2 outlines
    And "dbl" is drawn with 2 outlines
