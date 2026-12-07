Feature: The argo-cd chart, drawn from its default values
  Helm charts are an input of their own: the chart is rendered by Helm with the values given
  (none means the chart's defaults) and every resource of the release is drawn, grouped by
  component. Workloads hold their pod; the pod holds its volumes and its containers, and each
  container holds its volume mounts. A config map or secret feeds the pod volume it backs, the
  volume feeds each mount of it, and the mount sits in the container that mounts it; config
  maps and secrets read as environment variables point straight at the container. Config several components use is drawn in a
  `shared` group. References to things the chart does not create are drawn too, dashed, and so
  are the network peers outside the release that policies let in.

  Background:
    Given the "argo-cd" chart
    When the chart is rendered

  Scenario: The release is what Helm renders
    Then the release has 6 "Deployment" resources
    And the release has 1 "StatefulSet" resource
    And the release has 8 "ConfigMap" resources
    And the release has 3 "CustomResourceDefinition" resources
    And every resource in the manifests is drawn exactly once
    And every edge connects two drawn things

  Scenario: Workloads hold their pod, and the pod its containers
    Then every pod's containers are drawn inside their workload

  Scenario: Config maps and secrets back pod volumes, which containers mount
    Then every volume mount is a node of its container, mounting its pod volume
    And every volume backed by a config map, secret or claim is fed by it
    And container "server" of "Deployment/argocd-server" mounts "ConfigMap/argocd-ssh-known-hosts-cm" at "/app/config/ssh"
    And container "redis" of "Deployment/argocd-redis" mounts "ConfigMap/argocd-redis-health-configmap" at "/health"
    And container "application-controller" of "StatefulSet/argocd-application-controller" mounts "ConfigMap/argocd-cmd-params-cm" at "/home/argocd/params"

  Scenario: One pod volume, mounted by an init container and an app container
    Then container "copyutil" of "Deployment/argocd-dex-server" mounts the pod volume "static-files" at "/shared"
    And container "dex-server" of "Deployment/argocd-dex-server" mounts the pod volume "static-files" at "/shared"

  Scenario: Environment variables read from config maps and secrets
    Then every environment reference is an edge into its container
    And container "redis" of "Deployment/argocd-redis" reads 1 variable from "Secret/argocd-redis"

  Scenario: Services route to the containers their target ports reach
    Then "Service/argocd-server" routes "http 80→8080, https 443→8080" to container "server" of "Deployment/argocd-server"
    And "Service/argocd-repo-server" routes "tcp-repo-server 8081→repo-server" to container "repo-server" of "Deployment/argocd-repo-server"

  Scenario: Identity and access
    Then "ServiceAccount/argocd-server" points to the pod of "Deployment/argocd-server" as "runs as"
    And "Role/argocd-server" points to "ServiceAccount/argocd-server" as "argocd-server"
    And "ClusterRole/argocd-application-controller" points to "ServiceAccount/argocd-application-controller" as "argocd-application-controller"
    And "RoleBinding/argocd-server" is an edge, not a node

  Scenario: Policies select the pods they guard
    Then "NetworkPolicy/argocd-redis" points to the pod of "Deployment/argocd-redis" as "selects"

  Scenario: Policies let traffic in from pods of the release, and from outside it
    Then the pod of "Deployment/argocd-server" points to "NetworkPolicy/argocd-redis" as "ingress redis"
    And the pod of "Deployment/argocd-server" points to "NetworkPolicy/argocd-dex-server" as "ingress http, grpc"
    And Namespaces "all" outside the release points to "NetworkPolicy/argocd-dex-server" as "ingress metrics"
    And Anywhere "any source or destination" outside the release points to "NetworkPolicy/argocd-server" as "ingress all ports"

  Scenario: Things the chart references but does not create
    Then "Secret/argocd-redis" is drawn as missing
    And "Secret/argocd-repo-server-tls" is drawn as missing but optional
    And "ConfigMap/argocd-styles-cm" is drawn as missing but optional
    And "Secret/argocd-redis" is a ghost of "k8s/secret"
    And "Secret/argocd-repo-server-tls" is a ghost of "k8s/secret"
    And "ConfigMap/argocd-styles-cm" is a ghost of "k8s/configmap"

  Scenario: Helm hooks are marked
    Then "Job/argocd-redis-secret-init" is drawn as a helm hook

  Scenario: Resources are grouped by component
    Then "Deployment/argocd-server" is inside the group "server"
    And "Service/argocd-repo-server" is inside the group "repo-server"

  Scenario: Config goes with the component that uses it, or is shared
    Then "ConfigMap/argocd-cm" is inside the group "shared"
    And "ConfigMap/argocd-ssh-known-hosts-cm" is inside the group "shared"
    And "Secret/argocd-repo-server-tls" is inside the group "shared"
    And "ConfigMap/argocd-redis-health-configmap" is inside the group "redis"
    And "ConfigMap/argocd-gpg-keys-cm" is inside the group "shared"
    And "ServiceAccount/argocd-server" is inside the group "server"

  Scenario: A cluster role goes with the component it is granted to
    Then "ClusterRole/argocd-application-controller" is inside the group "application-controller"
    And "ClusterRole/argocd-server" is inside the group "server"

  Scenario: Components pack around what they share
    When the chart is laid out
    Then the group "shared" is in the middle of its namespace

  Scenario: Grouping by namespace only
    Given resources grouped by namespace
    When the chart is rendered
    Then every resource in the manifests is drawn exactly once
    And every pod's containers are drawn inside their workload

  Scenario: In the isometric view, each workload is the shelf its pod's contents stand on
    When the chart is composed for the isometric view
    Then every workload is a chassis with its pod's contents standing on it
    And every edge of the flat view is kept, or moved from a pod to its workload

  Scenario: The release lays out
    When the chart is laid out
    Then every node and edge is placed
    And no two nodes overlap
