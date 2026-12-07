Feature: The argo-workflows chart
  A workflow controller and a server, each in its component with the cluster roles granted to
  its service account. The chart also creates a role and binding for workflow pods in every
  namespace workflows run in (the release namespace and `default`), bound to a service account
  it does not create, and a pre-install hook job that installs the CRDs.

  Scenario: The release is what Helm renders
    Given the "argo-workflows" chart
    When the chart is rendered
    Then the release has 2 "Deployment" resources
    And the release has 8 "ClusterRole" resources
    And the release spans the namespaces "argo-workflows, default"
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things

  Scenario: Cluster roles go with the component they are granted to
    Given the "argo-workflows" chart
    When the chart is rendered
    Then "ClusterRole/argo-workflows-server" points to "ServiceAccount/argo-workflows-server" as "argo-workflows-server"
    And "ClusterRole/argo-workflows-server" is inside the group "server"
    And "ClusterRole/argo-workflows-workflow-controller" is inside the group "workflow-controller"
    And "ClusterRoleBinding/argo-workflows-server" is an edge, not a node

  Scenario: Workflow pods run as a service account in each workflow namespace
    Given the "argo-workflows" chart
    When the chart is rendered
    Then "default/Role/argo-workflows-workflow" points to "default/ServiceAccount/argo-workflow" as "argo-workflows-workflow"
    And "argo-workflows/Role/argo-workflows-workflow" points to "argo-workflows/ServiceAccount/argo-workflow" as "argo-workflows-workflow"
    And "default/ServiceAccount/argo-workflow" is drawn as missing

  Scenario: The server's service reaches its container
    Given the "argo-workflows" chart
    When the chart is rendered
    Then "Service/argo-workflows-server" routes "2746" to container "argo-server" of "Deployment/argo-workflows-server"
    And "ServiceAccount/argo-workflows-server" points to the pod of "Deployment/argo-workflows-server" as "runs as"

  Scenario: The CRD install job is a hook
    Given the "argo-workflows" chart
    When the chart is rendered
    Then "Job/argo-workflows-crd-install" is drawn as a helm hook

  Scenario: The release lays out
    Given the "argo-workflows" chart
    When the chart is laid out
    Then every node and edge is placed
    And no two nodes overlap

  Scenario Outline: <values>
    Given the "argo-workflows" chart
    And the chart's values file "ci/<values>.yaml"
    When the chart is rendered
    Then every resource in the manifests is drawn exactly once
    And every pod's containers are drawn inside their workload
    And every volume mount is a node of its container, mounting its pod volume
    And every environment reference is an edge into its container
    And every edge connects two drawn things
    When the chart is composed for the isometric view
    Then every workload is a chassis with its pod's contents standing on it
    And every edge of the flat view is kept, or moved from a pod to its workload

    Examples:
      | values                               |
      | aa-minimal-crds-values               |
      | default-values                       |
      | enable-artifact-repo-ref             |
      | enable-artifact-repo-values          |
      | enable-ingress-values                |
      | enable-metrics-values                |
      | enable-rbac-values                   |
      | enable-server-liveness-probe-values  |
      | ha-values                            |
