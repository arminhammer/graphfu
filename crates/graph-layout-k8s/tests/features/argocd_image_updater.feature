Feature: The argocd-image-updater chart
  One controller without component labels, mounting its config maps and secrets, with a
  cluster role and two namespaced roles. The secrets are not created by the chart.

  Background:
    Given the "argocd-image-updater" chart
    When the chart is rendered

  Scenario: The release is what Helm renders
    Then the release has 1 "Deployment" resource
    And the release has 2 "Role" resources
    And the release has 2 "ConfigMap" resources
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things

  Scenario: The controller mounts its config, and secrets the chart does not create
    Then container "argocd-image-updater-controller" of "Deployment/argocd-image-updater-controller" mounts "ConfigMap/argocd-image-updater-config" at "/app/config"
    And "Secret/argocd-image-updater-tls" is drawn as missing but optional

  Scenario: Both roles and the cluster role are granted to the controller's service account
    Then "Role/argocd-image-updater" points to "ServiceAccount/argocd-image-updater" as "argocd-image-updater"
    And "Role/argocd-image-updater-leader-election-role" points to "ServiceAccount/argocd-image-updater" as "argocd-image-updater-leader-election-rolebinding"
    And "ClusterRole/argocd-image-updater" points to "ServiceAccount/argocd-image-updater" as "argocd-image-updater"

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
      | values                          |
      | enable-extra-objects-values     |
      | enable-ingress-values           |
      | enable-service-metrics-values   |
      | priority-class-values           |
