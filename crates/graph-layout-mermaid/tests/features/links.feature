Feature: Links
  Arrowheads, line styles and text on links, and the ways of chaining them.

  Scenario: Arrows, open links and both ways
    Given the diagram:
      """
      flowchart LR
        a --> b
        b --- c
        c <--> d
        d --o e
        e --x f
      """
    When the diagram is drawn
    Then the edge from "a" to "b" is directed
    And the edge from "b" to "c" is undirected
    And the edge from "c" to "d" is bidirectional
    And the edge from "d" to "e" is directed
    And the edge from "e" to "f" is directed

  Scenario: Line styles
    Given the diagram:
      """
      flowchart LR
        a -.-> b
        b ==> c
        c ~~~ d
        d -..-> e
        e ===> f
      """
    When the diagram is drawn
    Then the edge from "a" to "b" is dotted
    And the edge from "b" to "c" is thick
    And the edge from "c" to "d" is invisible
    And the edge from "d" to "e" is dotted
    And the edge from "e" to "f" is thick

  Scenario: Text on links, in either notation
    Given the diagram:
      """
      flowchart LR
        a -->|yes| b
        b --> |no, really| c
        c -- maybe --> d
        d == strongly ==> e
        e -. rarely .-> f
        f -- quietly --- g
        g -->|"a | b"| h
      """
    When the diagram is drawn
    Then the edge from "a" to "b" is labeled "yes"
    And the edge from "b" to "c" is labeled "no, really"
    And the edge from "c" to "d" is labeled "maybe"
    And the edge from "d" to "e" is labeled "strongly"
    And the edge from "d" to "e" is thick
    And the edge from "e" to "f" is labeled "rarely"
    And the edge from "e" to "f" is dotted
    And the edge from "f" to "g" is labeled "quietly"
    And the edge from "f" to "g" is undirected

  Scenario: Chains and groups
    Given the diagram:
      """
      flowchart LR
        a --> b --> c
        d & e --> f & g
      """
    When the diagram is drawn
    Then there are 7 nodes, 0 subgraphs and 6 edges
    And there is an edge from "a" to "b"
    And there is an edge from "b" to "c"
    And there is an edge from "d" to "f"
    And there is an edge from "d" to "g"
    And there is an edge from "e" to "f"
    And there is an edge from "e" to "g"
    And there is no edge from "a" to "c"

  Scenario: Links without spaces
    Given the diagram:
      """
      flowchart LR
        a-->b-->|x|c
        c---d
      """
    When the diagram is drawn
    Then there are 4 nodes, 0 subgraphs and 3 edges
    And the edge from "b" to "c" is labeled "x"

  Scenario: A link may repeat and a node may link to itself
    Given the diagram:
      """
      flowchart LR
        a --> a
        a --> b
        a --> b
      """
    When the diagram is drawn
    Then there are 2 nodes, 0 subgraphs and 3 edges
