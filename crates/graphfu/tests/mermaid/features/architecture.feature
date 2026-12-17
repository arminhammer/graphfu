Feature: Architecture diagrams
  `architecture-beta` diagrams are services in groups, joined at the sides of their icons.
  Groups are containers, services are nodes with the icon they name, and the sides an edge
  uses are ports, so the layout keeps them.

  Scenario: Services, groups and the icons they name
    Given the diagram:
      """
      architecture-beta
          group api(cloud)[API]
          group data(cloud)[Data] in api

          service server(server)[Server] in api
          service db(database)[Database] in data
          service disk(disk)[Storage] in data
          service net(internet)[Internet]
          service fn(logos:aws-lambda)[Function]
          service argo(cncf:argo)[Argo]
          service pod(k8s:pod)[Pod]
          service plain[Plain]
          service lb(logos:aws-elb)[LB]
          service bucket(aws:s3)[Bucket]
      """
    When the diagram is drawn
    Then there are 10 nodes, 2 subgraphs and 0 edges
    And the subgraph "api" is titled "API"
    And "server" is inside "api"
    And "data" is inside "api"
    And "db" is inside "data"
    And "disk" is inside "data"
    And "net" is not inside any subgraph
    And "server" is a rectangle
    And "db" is a cylinder
    And "net" is a cloud
    And "server" is drawn as "catalog/server/server-cube"
    And "db" is drawn as "catalog/server/storage-server-ssd"
    And "disk" is drawn as "catalog/server/storage-server-hdd"
    And "net" is drawn as "catalog/cloud/cloud_white_front"
    And "fn" is drawn as "aws/lambda"
    And "argo" is drawn as "cncf/argo"
    And "pod" is drawn as "k8s/pod"
    And "plain" is drawn as "catalog/server/server-cube"
    And "plain" is labeled "Plain"
    And "lb" is drawn as "aws/elastic-load-balancing"
    And "bucket" is drawn as "aws/simple-storage-service"
    And the subgraph "api" has the icon "catalog/cloud/cloud_cyan_front"

  Scenario: Edges join the sides of services
    Given the diagram:
      """
      architecture-beta
          service a(server)[A]
          service b(server)[B]
          service c(database)[C]
          a:R -- L:b
          b:B --> T:c
          c:L <-- R:a
          a:T <--> B:c
      """
    When the diagram is drawn
    Then the edge from "a" to "b" leaves by "R" and enters by "L"
    And the edge from "a" to "b" is undirected
    And the edge from "b" to "c" is directed
    And the edge from "b" to "c" leaves by "B" and enters by "T"
    # `c:L <-- R:a` points at c, from a
    And the edge from "a" to "c" leaves by "R" and enters by "L"
    And the edge from "a" to "c" is directed
    And "a" has ports on right,top
    And "c" has ports on top,left,bottom

  Scenario: Groups and junctions are edge ends too
    Given the diagram:
      """
      architecture-beta
          group left(cloud)[Left]
          group right(cloud)[Right]
          service a(server)[A] in left
          service b(server)[B] in right
          junction j in left
          a:R -- L:j
          j:R -- L:b
          left{group}:R -- L:right{group}
      """
    When the diagram is drawn
    Then there are 3 nodes, 2 subgraphs and 3 edges
    And "j" is inside "left"
    And there is an edge from "left" to "right"
    And the edge from "left" to "right" has no ports
    And the edge from "left" to "right" is dotted
    And the edge from "left" to "right" is thick
    And the edge from "a" to "j" is solid
    And "j" has ports on left,right

  Scenario: Hyphens are part of an ID
    Given the diagram:
      """
      architecture-beta
          service my-db(database)[DB]
          service web-1(server)[Web]
          web-1:R --> L:my-db
      """
    When the diagram is drawn
    Then there is an edge from "web-1" to "my-db"

  Scenario: Comments, front matter and a Markdown fence
    Given the diagram:
      """
      ```mermaid
      ---
      title: Tiny
      ---
      architecture-beta
          %% nothing to see
          service a(server)[A]
          service b(server)[B]
          a:R -- L:b
      ```
      """
    When the diagram is drawn
    Then the title is "Tiny"
    And there are 2 nodes, 0 subgraphs and 1 edges

  Scenario: Edges across the sides flow across, and edges down flow down
    Given the diagram:
      """
      architecture-beta
          service a(server)[A]
          service b(server)[B]
          a:R -- L:b
      """
    When the diagram is drawn
    Then the diagram flows right

  Scenario: Edges along the vertical flow down
    Given the diagram:
      """
      architecture-beta
          service a(server)[A]
          service b(server)[B]
          a:B -- T:b
      """
    When the diagram is drawn
    Then the diagram flows down

  Scenario Outline: Mistakes are reported where they are
    Given the diagram:
      """
      architecture-beta
          service a(server)[A]
          <line>
      """
    When the diagram is drawn
    Then reading fails at line 3, column <column>

    Examples:
      | line                | column |
      | service a[Again]    | 13     |
      | service b in nope   | 18     |
      | service b in a      | 18     |
      | a:R -- L:ghost      | 14     |
      | a:X -- L:a          | 7      |
      | a -- L:a            | 6      |
      | group g(cloud       | 18     |

  Scenario: A group must be written as one in an edge
    Given the diagram:
      """
      architecture-beta
          group g(cloud)[G]
          service a(server)[A]
          a:R -- L:g
      """
    When the diagram is drawn
    Then reading fails because of "is a group"

  Scenario: Architecture diagrams are laid out completely
    Given the fixture "stack.mmd"
    When the diagram is laid out
    Then every node and edge is placed
