@implemented
Feature: Composing hosts and replica groups before a spatial layout
  Hosts with their workloads, and replica groups, become single blocks so the layout places
  them as one thing. Only things that are connected to as a whole are combined, so no edge
  ever has to reach into a block.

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
        n2: { icon: k8s/node; db: { icon: k8s/pod } }
        svc: { icon: k8s/svc }
        svc -> n1
        n1 -> n2
        n1.cm -> svc
      }
      batch: { icon: k8s/deployment; j1: { icon: k8s/pod }; j2: { icon: k8s/pod } }
      ns: { icon: k8s/namespace; a: { icon: k8s/pod } }
      """

  Scenario: A host and its pods become one block
    When the diagram is composed
    Then "cluster.n1" is a block
    And "cluster.n1.web" stands on "cluster.n1" in slot 0
    And "cluster.n1.api" stands on "cluster.n1" in slot 1
    And "cluster.n1.shop.s1" stands on "cluster.n1" in slot 2
    And the block "cluster.n1" has 4 hover targets

  Scenario: Leaves that are not workloads move out of their host
    When the diagram is composed
    Then "cluster.n1.cm" is a leaf of "cluster"
    And "cluster.n1.cm" is not combined

  Scenario: A replica group that is on no host becomes a stack
    When the diagram is composed
    Then "batch" is a block
    And "batch.j2" stands on "batch" in slot 1

  Scenario: Other containers stay zones
    When the diagram is composed
    Then "ns" is a zone
    And "cluster" is a zone

  Scenario: Edges are kept as they are
    When the diagram is composed
    Then the edges are unchanged

  Scenario: A host connected to something inside it stays a zone
    Given the diagram
      """
      n1: { icon: k8s/node; web: { icon: k8s/pod }; api: { icon: k8s/pod } }
      g: { icon: k8s/deployment; p1: { icon: k8s/pod }; p2: { icon: k8s/pod } }
      lb: { icon: k8s/svc }
      lb -> n1.web
      lb -> g.p2
      """
    When the diagram is composed
    Then "n1" is a zone
    And "g" is a zone
    And "n1.web" is not combined

  Scenario: A daemon set puts one pod on every host beside it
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
    And "c.n1.logs.agent" stands on "c.n1" in slot 1
    And "c.n2.logs.agent" stands on "c.n2" in slot 0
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
    Then "c.n1" is a zone
    And the edges leave "c.n1.logs, c.n2.logs"

  Scenario: Composing is deterministic
    When the diagram is composed
    Then composing it again gives the same result
