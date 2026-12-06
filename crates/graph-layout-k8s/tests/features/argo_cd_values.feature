Feature: The argo-cd chart, drawn with the values its own CI uses
  Every values file in the chart's `ci/` directory turns different parts of the chart on: high
  availability with redis-ha, autoscaling, the commit server, Gateway API routes, and more.
  Whatever they render, every resource is drawn and every mount and environment reference is
  an edge.

  Scenario Outline: <values>
    Given the "argo-cd" chart
    And the chart's values file "ci/<values>.yaml"
    When the chart is rendered
    Then every resource in the manifests is drawn exactly once
    And every pod's containers are drawn inside their workload
    And every volume mount is a node of its container, mounting its pod volume
    And every volume backed by a config map, secret or claim is fed by it
    And every environment reference is an edge into its container
    And every edge connects two drawn things
    When the chart is composed for the isometric view
    Then every workload is a chassis with its pod's contents standing on it
    And every edge of the flat view is kept, or moved from a pod to its workload

    Examples:
      | values                                              |
      | controller-service-values                           |
      | core-values                                         |
      | default-values                                      |
      | dynamic-sharding-values                             |
      | extension-values                                    |
      | external-redis-values                               |
      | extra-objects-map-values                            |
      | grpcroute-empty-matches                             |
      | grpcroute-h2c-values                                |
      | ha-autoscaling-values                               |
      | ha-static-values                                    |
      | httproute-empty-matches                             |
      | listenerset-defaults-values                         |
      | listenerset-httproute-custom-listeners-values       |
      | listenerset-httproute-multi-listeners-values        |
      | listenerset-values                                  |
      | metrics-namespace-selector-values                   |
      | notifications-cluster-role-application-namespaces-values |
      | notifications-cluster-role-custom-rules-values      |
      | notifications-cluster-role-self-service-values      |
      | notifications-cluster-role-values                   |
      | redis-tls-values                                    |
      | repo-server-rbac-values                             |
      | vpa-values                                          |
      | with-commit-server-values                           |

  Scenario: High availability lays out
    Given the "argo-cd" chart
    And the chart's values file "ci/ha-autoscaling-values.yaml"
    When the chart is laid out
    Then every node and edge is placed
    And no two nodes overlap
    And "HorizontalPodAutoscaler/argocd-server" points to "Deployment/argocd-server" as "scales"

  Scenario: Metrics may only be scraped from the monitoring namespace
    Given the "argo-cd" chart
    And the chart's values file "ci/metrics-namespace-selector-values.yaml"
    When the chart is rendered
    Then Namespaces "kubernetes.io/metadata.name=monitoring" outside the release points to "NetworkPolicy/argocd-application-controller" as "ingress metrics"
