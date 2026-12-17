Feature: Relating plain Kubernetes manifests
  Resource kinds and fields that the Argo charts do not use.

  Scenario: A cron job runs a pod that reads, mounts and pulls with secrets
    Given the manifests
      """
      apiVersion: batch/v1
      kind: CronJob
      metadata: {name: nightly}
      spec:
        jobTemplate:
          spec:
            template:
              metadata: {labels: {app: nightly}}
              spec:
                imagePullSecrets: [{name: registry}]
                volumes:
                  - name: bundle
                    projected:
                      sources:
                        - configMap: {name: settings}
                        - secret: {name: token}
                  - name: data
                    persistentVolumeClaim: {claimName: scratch}
                  - name: plain
                    configMap: {name: settings}
                  - name: keys
                    secret: {secretName: token}
                containers:
                  - name: run
                    image: busybox
                    envFrom:
                      - configMapRef: {name: settings}
                      - secretRef: {name: token}
      ---
      apiVersion: policy/v1
      kind: PodDisruptionBudget
      metadata: {name: keep}
      spec:
        selector: {matchLabels: {app: nightly}}
      """
    Then "ConfigMap/settings" backs the volume "bundle" of "CronJob/nightly"
    And "Secret/token" backs the volume "bundle" of "CronJob/nightly"
    And "PersistentVolumeClaim/scratch" backs the volume "data" of "CronJob/nightly"
    And "ConfigMap/settings" backs the volume "plain" of "CronJob/nightly"
    And "Secret/token" backs the volume "keys" of "CronJob/nightly"
    And "Secret/registry" points to the pod of "CronJob/nightly" as "pulls with"
    And "PodDisruptionBudget/keep" points to the pod of "CronJob/nightly" as "selects"
    And "Secret/registry" is drawn as missing

  Scenario: Selector expressions decide which pods are picked
    Given the manifests
      """
      apiVersion: v1
      kind: Pod
      metadata: {name: web, labels: {tier: front}}
      spec: {containers: [{name: c, image: nginx}]}
      ---
      apiVersion: policy/v1
      kind: PodDisruptionBudget
      metadata: {name: not-in}
      spec: {selector: {matchExpressions: [{key: tier, operator: NotIn, values: [back]}]}}
      ---
      apiVersion: policy/v1
      kind: PodDisruptionBudget
      metadata: {name: exists}
      spec: {selector: {matchExpressions: [{key: tier, operator: Exists}]}}
      ---
      apiVersion: policy/v1
      kind: PodDisruptionBudget
      metadata: {name: absent}
      spec: {selector: {matchExpressions: [{key: tier, operator: DoesNotExist}]}}
      ---
      apiVersion: policy/v1
      kind: PodDisruptionBudget
      metadata: {name: odd}
      spec: {selector: {matchExpressions: [{key: tier, operator: Near}]}}
      """
    Then "PodDisruptionBudget/not-in" points to the pod of "Pod/web" as "selects"
    And "PodDisruptionBudget/exists" points to the pod of "Pod/web" as "selects"
    And "PodDisruptionBudget/absent" has no edge to the pod of "Pod/web"
    And "PodDisruptionBudget/odd" has no edge to the pod of "Pod/web"

  Scenario: Network policy peers outside the release
    Given the manifests
      """
      apiVersion: networking.k8s.io/v1
      kind: NetworkPolicy
      metadata: {name: wall}
      spec:
        podSelector: {}
        ingress:
          - from:
              - ipBlock: {cidr: 10.0.0.0/8, except: [10.1.0.0/16]}
              - ipBlock: {cidr: 192.168.0.0/16}
              - podSelector: {matchLabels: {app: ghost}}
              - namespaceSelector: {}
            ports: [{port: 80}, {port: web}]
        egress:
          - {}
          - to:
              - namespaceSelector: {matchExpressions: [{key: team, operator: In, values: [a, b]}]}
                podSelector: {matchLabels: {app: db}}
      """
    Then "NetworkPolicy/wall" selects every pod of its namespace
    And IPBlock "10.0.0.0/8 except 10.1.0.0/16" outside the release points to "NetworkPolicy/wall" as "ingress 80, web"
    And IPBlock "192.168.0.0/16" outside the release points to "NetworkPolicy/wall" as "ingress 80, web"
    And Pods "app=ghost in default" outside the release points to "NetworkPolicy/wall" as "ingress 80, web"
    And Namespaces "all" outside the release points to "NetworkPolicy/wall" as "ingress 80, web"
    And "NetworkPolicy/wall" points to Anywhere "any source or destination" outside the release as "egress all ports"
    And "NetworkPolicy/wall" points to Namespaces "team In a,b, pods app=db" outside the release as "egress all ports"

  Scenario: Roles, subjects and aggregation
    Given the manifests
      """
      apiVersion: rbac.authorization.k8s.io/v1
      kind: ClusterRole
      metadata: {name: all}
      aggregationRule: {clusterRoleSelectors: [{matchLabels: {part: "yes"}}]}
      ---
      apiVersion: rbac.authorization.k8s.io/v1
      kind: ClusterRole
      metadata: {name: part, labels: {part: "yes"}}
      ---
      apiVersion: rbac.authorization.k8s.io/v1
      kind: RoleBinding
      metadata: {name: lonely}
      roleRef: {kind: Role, name: reader}
      ---
      apiVersion: rbac.authorization.k8s.io/v1
      kind: ClusterRoleBinding
      metadata: {name: roleless}
      subjects: [{kind: User, name: ann}]
      """
    Then "ClusterRole/all" points to "ClusterRole/part" as "aggregates"
    And "RoleBinding/lonely" points to "Role/reader" as "grants"
    And "ClusterRoleBinding/roleless" points to User "ann" outside the release as "subject"

  Scenario: Monitors, webhooks, certificates, custom resources and ingresses
    Given the manifests
      """
      apiVersion: v1
      kind: Service
      metadata: {name: api, labels: {app: api}}
      spec: {ports: [{port: 443}]}
      ---
      apiVersion: v1
      kind: Pod
      metadata: {name: worker, labels: {app: worker}}
      spec: {containers: [{name: c, image: w}]}
      ---
      apiVersion: monitoring.coreos.com/v1
      kind: ServiceMonitor
      metadata: {name: watch}
      spec: {selector: {matchLabels: {app: api}}}
      ---
      apiVersion: monitoring.coreos.com/v1
      kind: PodMonitor
      metadata: {name: pods}
      spec: {selector: {matchLabels: {app: worker}}}
      ---
      apiVersion: admissionregistration.k8s.io/v1
      kind: ValidatingWebhookConfiguration
      metadata: {name: check}
      webhooks: [{name: a.b, clientConfig: {service: {name: api, namespace: default}}}]
      ---
      apiVersion: apiregistration.k8s.io/v1
      kind: APIService
      metadata: {name: v1.example}
      spec: {service: {name: api, namespace: default}}
      ---
      apiVersion: cert-manager.io/v1
      kind: Certificate
      metadata: {name: tls}
      spec: {secretName: cert, issuerRef: {name: ca}}
      ---
      apiVersion: cert-manager.io/v1
      kind: Issuer
      metadata: {name: ca}
      ---
      apiVersion: apiextensions.k8s.io/v1
      kind: CustomResourceDefinition
      metadata: {name: widgets.example.io}
      spec: {group: example.io, names: {kind: Widget}}
      ---
      apiVersion: example.io/v1
      kind: Widget
      metadata: {name: one}
      ---
      apiVersion: networking.k8s.io/v1
      kind: IngressClass
      metadata: {name: nginx}
      ---
      apiVersion: networking.k8s.io/v1
      kind: Ingress
      metadata: {name: front}
      spec:
        ingressClassName: nginx
        tls: [{secretName: cert}]
        defaultBackend: {service: {name: api}}
        rules: [{http: {paths: [{backend: {serviceName: old}}]}}]
      """
    Then "ServiceMonitor/watch" points to "Service/api" as "scrapes"
    And "PodMonitor/pods" points to the pod of "Pod/worker" as "scrapes"
    And "Service/api" points to "ValidatingWebhookConfiguration/check" as "serves"
    And "Service/api" points to "APIService/v1.example" as "serves"
    And "Certificate/tls" points to "Secret/cert" as "tls"
    And "Certificate/tls" points to "Issuer/ca" as "uses"
    And "CustomResourceDefinition/widgets.example.io" points to "Widget/one" as "defines"
    And "Secret/cert" points to "Ingress/front" as "tls"
    And "Ingress/front" points to "IngressClass/nginx" as "uses"

  Scenario Outline: Less common kinds have their own icons
    Given the manifests
      """
      apiVersion: argoproj.io/v1alpha1
      kind: AnalysisTemplate
      metadata: {name: x}
      ---
      apiVersion: argoproj.io/v1alpha1
      kind: Experiment
      metadata: {name: x}
      ---
      apiVersion: argoproj.io/v1alpha1
      kind: WorkflowTaskSet
      metadata: {name: x}
      ---
      apiVersion: argoproj.io/v1alpha1
      kind: CronWorkflow
      metadata: {name: x}
      ---
      apiVersion: argoproj.io/v1alpha1
      kind: EventSource
      metadata: {name: x}
      ---
      apiVersion: argoproj.io/v1alpha1
      kind: EventBus
      metadata: {name: x}
      ---
      apiVersion: apps/v1
      kind: ReplicaSet
      metadata: {name: x}
      ---
      apiVersion: apps/v1
      kind: DaemonSet
      metadata: {name: x}
      ---
      apiVersion: v1
      kind: PersistentVolume
      metadata: {name: x}
      ---
      apiVersion: v1
      kind: Endpoints
      metadata: {name: x}
      ---
      apiVersion: storage.k8s.io/v1
      kind: StorageClass
      metadata: {name: x}
      ---
      apiVersion: v1
      kind: LimitRange
      metadata: {name: x}
      ---
      apiVersion: v1
      kind: ResourceQuota
      metadata: {name: x}
      ---
      apiVersion: scheduling.k8s.io/v1
      kind: PriorityClass
      metadata: {name: x}
      ---
      apiVersion: monitoring.coreos.com/v1
      kind: PrometheusRule
      metadata: {name: x}
      ---
      apiVersion: admissionregistration.k8s.io/v1
      kind: MutatingWebhookConfiguration
      metadata: {name: x}
      """
    Then every "<kind>" is drawn as "<icon>"

    Examples:
      | kind | icon |
      | AnalysisTemplate | argo/analysis |
      | Experiment | argo/experiment |
      | WorkflowTaskSet | argo/workflow |
      | CronWorkflow | argo/cronworkflow |
      | EventSource | argo/eventsource |
      | EventBus | argo/eventbus |
      | ReplicaSet | k8s/replicaset |
      | DaemonSet | k8s/daemonset |
      | PersistentVolume | k8s/pv |
      | Endpoints | k8s/endpoints |
      | StorageClass | k8s/storageclass |
      | LimitRange | k8s/limitrange |
      | ResourceQuota | k8s/resourcequota |
      | PriorityClass | k8s/priorityclass |
      | PrometheusRule | k8s/prometheusrule |
      | MutatingWebhookConfiguration | k8s/mutatingwebhook |

  Scenario: Services find their containers by port
    Given the manifests
      """
      apiVersion: apps/v1
      kind: StatefulSet
      metadata: {name: db}
      spec:
        serviceName: db
        selector: {matchLabels: {app: db}}
        volumeClaimTemplates: [{metadata: {name: data}}]
        template:
          metadata: {labels: {app: db}}
          spec:
            volumes: [{name: odd}]
            containers:
              - name: main
                image: pg
                ports: [{name: sql, containerPort: 5432}]
                volumeMounts: [{name: data, mountPath: /var/lib, subPath: pg, readOnly: true}]
              - name: side
                image: exporter
                ports: [{containerPort: 9100}]
      ---
      apiVersion: v1
      kind: Service
      metadata: {name: db}
      spec:
        selector: {app: db}
        ports: [{port: 5432, targetPort: sql}, {name: metrics, port: 80, targetPort: 9100}]
      ---
      apiVersion: v1
      kind: Service
      metadata: {name: bare}
      spec: {selector: {app: db}}
      ---
      apiVersion: v1
      kind: Service
      metadata: {name: everything}
      spec: {selector: {}, ports: [{port: 1}]}
      """
    Then "Service/db" routes "5432→sql" to container "main" of "StatefulSet/db"
    And "Service/db" routes "metrics 80→9100" to container "side" of "StatefulSet/db"
    And "Service/bare" points to the pod of "StatefulSet/db" as ""
    And "Service/everything" has no edge to the pod of "StatefulSet/db"
    And container "main" of "StatefulSet/db" mounts the pod volume "data" at "/var/lib"

  Scenario: Incomplete objects are passed over
    Given the manifests
      """
      apiVersion: apps/v1
      kind: Deployment
      metadata: {name: half}
      spec:
        template:
          metadata: {labels: {app: half}}
          spec:
            imagePullSecrets: [{}]
            volumes: [{}]
            containers:
              - {}
              - name: c
                image: i
                volumeMounts: [{}]
                env: [{name: A, valueFrom: {configMapKeyRef: {}}}, {name: B}]
                envFrom: [{configMapRef: {}}, {}]
      ---
      apiVersion: apps/v1
      kind: StatefulSet
      metadata: {name: nameless}
      spec:
        volumeClaimTemplates: [{}]
        template: {spec: {containers: [{name: c, image: i}]}}
      ---
      apiVersion: v1
      kind: Service
      metadata: {name: odd}
      spec: {selector: {app: half}, ports: [{port: 80, targetPort: true}]}
      ---
      apiVersion: networking.k8s.io/v1
      kind: NetworkPolicy
      metadata: {name: open}
      spec: {ingress: [{ports: [{port: true}, {}]}]}
      ---
      apiVersion: monitoring.coreos.com/v1
      kind: ServiceMonitor
      metadata: {name: blind}
      spec: {}
      ---
      apiVersion: admissionregistration.k8s.io/v1
      kind: MutatingWebhookConfiguration
      metadata: {name: remote}
      webhooks: [{name: a.b, clientConfig: {url: "https://example.com"}}]
      ---
      apiVersion: apiregistration.k8s.io/v1
      kind: APIService
      metadata: {name: local}
      spec: {}
      ---
      apiVersion: cert-manager.io/v1
      kind: Certificate
      metadata: {name: blank}
      spec: {}
      ---
      apiVersion: gateway.networking.k8s.io/v1
      kind: HTTPRoute
      metadata: {name: nowhere}
      spec: {parentRefs: [{}], rules: [{backendRefs: [{}, {kind: Bucket, name: b}]}]}
      ---
      apiVersion: networking.k8s.io/v1
      kind: Ingress
      metadata: {name: empty}
      spec: {rules: [{http: {paths: [{}]}}], tls: [{}]}
      ---
      apiVersion: rbac.authorization.k8s.io/v1
      kind: RoleBinding
      metadata: {name: people}
      roleRef: {kind: Role}
      subjects: [{}, {kind: Group, name: ops}]
      """
    Then "RoleBinding/people" points to Group "ops" outside the release as "subject"
    And "Service/odd" routes "80" to container "c" of "Deployment/half"
    And every edge connects two drawn things
