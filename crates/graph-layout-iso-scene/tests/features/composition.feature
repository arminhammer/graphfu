@implemented
Feature: Layering hosts, sets and pods before a spatial layout
  What a grouping becomes depends on what the diagram holds. The lowest grouping above the
  leaves is a block: one icon with its leaves standing on it. A grouping that holds other
  groupings, or whose leaves are connected to, is a level: a plate under its children,
  which the layout places one by one. Sets (deployments, daemon sets, ...) are always levels.

  Background:
    Given the diagram
      """
      cluster: {
        n1: {
          icon: k8s/node
          web: { icon: k8s/pod }
          api: { icon: k8s/pod }
          cm: { icon: k8s/configmap }
          shop: { icon: k8s/deployment; s1: { icon: k8s/pod }; s2: { icon: k8s/pod } }
        }
        n2: { icon: k8s/node; db: { icon: k8s/pod }; cfg: { icon: k8s/configmap } }
        n3: { icon: k8s/node; shop: { icon: k8s/deployment; s3: { icon: k8s/pod } } }
        svc: { icon: k8s/svc }
        svc -> n1
        n1 -> n2
        n2.cfg -> svc
      }
      batch: { icon: k8s/deployment; j1: { icon: k8s/pod }; j2: { icon: k8s/pod } }
      ns: { icon: k8s/namespace; a: { icon: k8s/pod } }
      """

  Scenario: A node of pods becomes one block
    When the diagram is composed
    Then "cluster.n2" is a block
    And "cluster.n2.db" stands on "cluster.n2" in slot 0
    And the block "cluster.n2" has 1 hover targets

  Scenario: Leaves that are not workloads move out of a block
    When the diagram is composed
    Then "cluster.n2.cfg" is a leaf of "cluster"
    And "cluster.n2.cfg" is not combined

  Scenario: A node holding a set is a level, and everything on it stays put
    When the diagram is composed
    Then "cluster.n1" is a level
    And "cluster.n1.shop" is a level
    And "cluster.n1.web" is a leaf of "cluster.n1"
    And "cluster.n1.cm" is a leaf of "cluster.n1"
    And "cluster.n1.shop.s1" is a leaf of "cluster.n1.shop"

  Scenario: A set with no node is the level under its pods
    When the diagram is composed
    Then "batch" is a level
    And "batch.j2" is a leaf of "batch"

  Scenario: A set has one color on every node
    When the diagram is composed
    Then "cluster.n1.shop" and "cluster.n3.shop" have the same color
    And "cluster.n1.shop" and "batch" have different colors

  Scenario: Other containers stay zones
    When the diagram is composed
    Then "ns" is a zone
    And "cluster" is a zone

  Scenario: Edges are kept as they are
    When the diagram is composed
    Then the edges are unchanged

  Scenario: A node connected to one of its pods is a level
    Given the diagram
      """
      n1: { icon: k8s/node; web: { icon: k8s/pod }; api: { icon: k8s/pod } }
      lb: { icon: k8s/svc }
      lb -> n1.web
      """
    When the diagram is composed
    Then "n1" is a level
    And "n1.web" is not combined

  Scenario: A daemon set puts a one-pod set on every node beside it
    Given the diagram
      """
      c: {
        n1: { icon: k8s/node; web: { icon: k8s/pod } }
        n2: { icon: k8s/node }
        logs: { icon: k8s/daemonset; agent: { icon: k8s/pod } }
      }
      """
    When the diagram is composed
    Then the copies of "c.logs.agent" are "c.n1.logs.agent, c.n2.logs.agent"
    And "c.n1" is a level
    And "c.n2.logs" is a level
    And "c.n2.logs.agent" is a leaf of "c.n2.logs"
    And "c.logs" is gone

  Scenario: An edge to a daemon set becomes one edge per copy
    Given the diagram
      """
      c: {
        n1: { icon: k8s/node; web: { icon: k8s/pod } }
        n2: { icon: k8s/node }
        logs: { icon: k8s/daemonset; agent: { icon: k8s/pod } }
        sink: { icon: k8s/svc }
        logs -> sink
      }
      """
    When the diagram is composed
    Then the edges leave "c.n1.logs, c.n2.logs"

  Scenario: Composing is deterministic
    When the diagram is composed
    Then composing it again gives the same result
