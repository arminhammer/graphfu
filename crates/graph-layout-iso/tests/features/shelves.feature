@implemented
Feature: What the shelf is depends on what the diagram holds
  A shelf is a block whose workloads stand on it. When a diagram has hosts (Kubernetes nodes,
  ECS instances, EC2 machines), the hosts are the shelves and sets are levels on them. A
  diagram without hosts, such as a rendered Helm chart, still has sets: then each set
  (deployment, stateful set, job, ...) is the shelf. A set of pods is one block with its pods
  standing on it. A set holding a pod that lists what runs in it (containers, volumes, volume
  mounts) is drawn as a chassis, and the pod's contents stand on it, laid out with their edges
  just as in the flat view; edges to the pod itself end at the set.

  Background:
    Given the diagram
      """
      app: {
        icon: k8s/namespace
        web: {
          icon: k8s/deployment
          pod: {
            icon: k8s/pod
            server: server
            sidecar: sidecar
            tmp: { shape: cylinder }
            tmp -> server: /tmp
          }
        }
        jobs: { icon: k8s/job; j1: { icon: k8s/pod }; j2: { icon: k8s/pod } }
        cfg: { icon: k8s/configmap }
        svc: { icon: k8s/svc }
        sa: { shape: person }
        cfg -> web.pod.server: /etc/web
        cfg -> web.pod.sidecar: /etc/web
        cfg -> web.pod.sidecar: /etc/sidecar
        svc -> web.pod.server: http 80
        sa -> web.pod: runs as
        sa -> jobs.j1: runs as
      }
      """

  Scenario: Without hosts, a set holding a pod spec is the shelf for what the pod lists
    When the diagram is composed
    Then "app.web" is a level
    And "app.web" is dressed as a "Kubernetes" chassis
    And "app.web.pod" is gone
    And "app.web.pod.server" is a leaf of "app.web"
    And "app.web.pod.tmp" is a leaf of "app.web"
    And "app.cfg" is a leaf of "app"

  Scenario: A set of pod leaves is one shelf block with its pods on it
    When the diagram is composed
    Then "app.jobs" is a block
    And "app.jobs.j1" stands on "app.jobs" in slot 0
    And "app.jobs.j2" stands on "app.jobs" in slot 1
    And the block "app.jobs" has 2 hover targets

  Scenario: Edges keep their ends on the shelf, and edges to the pod end at the set
    When the diagram is composed
    Then the edge from "app.cfg" to "app.web.pod.server" is labeled "/etc/web"
    And the edge from "app.web.pod.tmp" to "app.web.pod.server" is labeled "/tmp"
    And the edge from "app.svc" to "app.web.pod.server" is labeled "http 80"
    And there is one edge from "app.sa" to "app.web" labeled "runs as"
    And there is one edge from "app.sa" to "app.jobs" labeled "runs as"
    And no edge ends at "app.web.pod"

  Scenario: With a host anywhere in the diagram, sets stay levels
    Given the diagram
      """
      n1: { icon: k8s/node; a: { icon: k8s/pod } }
      web: { icon: k8s/deployment; w1: { icon: k8s/pod }; w2: { icon: k8s/pod } }
      """
    When the diagram is composed
    Then "n1" is a block
    And "web" is a level
    And the edges are unchanged

  Scenario: Only hosts of the same platform make sets levels
    An EC2 instance runs no ECS service and no deployment, so they stay the shelves for their
    own workloads; an ECS instance does run ECS services, and then they are levels on it.
    Given the diagram
      """
      vm: { icon: aws/ec2 }
      svc: { icon: ecs/service; task: { icon: ecs/task; web: web } }
      """
    When the diagram is composed
    Then "svc" is dressed as a "ECS" chassis
    And "svc.task" is gone
    Given the diagram
      """
      host: { icon: ecs/instance; svc: { icon: ecs/service; t1: { icon: ecs/task } } }
      """
    When the diagram is composed
    Then "host.svc" is a level
