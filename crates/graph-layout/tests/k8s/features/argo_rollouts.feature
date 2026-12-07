Feature: The argo-rollouts chart
  One controller, its config, and the cluster roles it runs with. The aggregate-to-view, -edit
  and -admin roles are granted to no one by the chart: they stay cluster-scoped.

  Background:
    Given the "argo-rollouts" chart
    When the chart is rendered

  Scenario: The release is what Helm renders
    Then the release has 1 "Deployment" resource
    And the release has 4 "ClusterRole" resources
    And the release has 5 "CustomResourceDefinition" resources
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things

  Scenario: The controller runs with its cluster role
    Then "ServiceAccount/argo-rollouts" points to the pod of "Deployment/argo-rollouts" as "runs as"
    And "ClusterRole/argo-rollouts" points to "ServiceAccount/argo-rollouts" as "argo-rollouts"
    And "ClusterRole/argo-rollouts" is inside the group "rollouts-controller"
    And container "argo-rollouts" of "Deployment/argo-rollouts" mounts the pod volume "tmp" at "/tmp"

  Scenario Outline: <values>
    Given the chart's values file "ci/<values>.yaml"
    When the chart is laid out
    Then every resource in the manifests is drawn exactly once
    And every pod's containers are drawn inside their workload
    And every volume mount is a node of its container, mounting its pod volume
    And every environment reference is an edge into its container
    And every edge connects two drawn things
    And every node and edge is placed
    And no two nodes overlap
    When the chart is composed for the isometric view
    Then every workload is a chassis with its pod's contents standing on it
    And every edge of the flat view is kept, or moved from a pod to its workload

    Examples:
      | values                       |
      | default-values               |
      | enable-dashboard-values      |
      | enable-extra-objects-values  |
