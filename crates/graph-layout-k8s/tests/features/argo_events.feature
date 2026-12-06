Feature: The argo-events chart
  A controller manager reading its config map, with the cluster role granted to it. The events
  webhook's service account is created even though the webhook is off.

  Background:
    Given the "argo-events" chart
    When the chart is rendered

  Scenario: The release is what Helm renders
    Then the release has 1 "Deployment" resource
    And the release has 2 "ServiceAccount" resources
    And the release has 3 "CustomResourceDefinition" resources
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things

  Scenario: The controller manager reads its config and runs with its cluster role
    Then container "controller-manager" of "Deployment/argo-events-controller-manager" mounts "ConfigMap/argo-events-controller-manager" at "/etc/argo-events"
    And "ClusterRole/argo-events-controller-manager" points to "ServiceAccount/argo-events-controller-manager" as "argo-events-controller-manager"
    And "ClusterRole/argo-events-controller-manager" is inside the group "controller-manager"

  Scenario Outline: <values>
    Given the chart's values file "ci/<values>.yaml"
    When the chart is laid out
    Then every resource in the manifests is drawn exactly once
    And every pod's containers are drawn inside their workload
    And every volume mount is a node of its container, mounting its pod volume
    And every volume backed by a config map, secret or claim is fed by it
    And every environment reference is an edge into its container
    And every edge connects two drawn things
    And every node and edge is placed
    And no two nodes overlap
    When the chart is composed for the isometric view
    Then every workload is a chassis with its pod's contents standing on it
    And every edge of the flat view is kept, or moved from a pod to its workload

    Examples:
      | values       |
      | test-values  |
