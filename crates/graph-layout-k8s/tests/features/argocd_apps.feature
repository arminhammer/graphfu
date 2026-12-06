Feature: The argocd-apps chart
  Argo CD applications, application sets and projects, as custom resources for an Argo CD
  installed elsewhere. With its default values the chart renders nothing.

  Scenario: The default release is empty
    Given the "argocd-apps" chart
    When the chart is rendered
    Then the release is empty

  Scenario: An application set the chart defines twice is drawn once, as defined last
    Given the "argocd-apps" chart
    And the chart's values file "ci/item-templates.yaml"
    When the chart is rendered
    Then the release has 1 "ApplicationSet" resource
    And every resource in the manifests is drawn exactly once

  Scenario Outline: <values>
    Given the "argocd-apps" chart
    And the chart's values file "ci/<values>.yaml"
    When the chart is laid out
    Then the release has <count> "<kind>" resources
    And every "<kind>" is drawn as "<icon>"
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things
    And every node and edge is placed
    And no two nodes overlap
    When the chart is composed for the isometric view
    Then every edge of the flat view is kept, or moved from a pod to its workload

    Examples:
      | values                                       | count | kind           | icon                 |
      | applications-values                          | 1     | Application    | argo/application     |
      | applications-multiple-sources-values         | 1     | Application    | argo/application     |
      | applicationsets-values                       | 2     | ApplicationSet | argo/applicationset  |
      | applicationsets-multiple-sources-values      | 1     | ApplicationSet | argo/applicationset  |
      | applicationsets-progressive-syncs-values     | 1     | ApplicationSet | argo/applicationset  |
      | item-templates                               | 1     | ApplicationSet | argo/applicationset  |
      | project-descriptions-values                  | 8     | AppProject     | argo/appproject      |
      | project-destination-service-accounts-values  | 1     | AppProject     | argo/appproject      |
