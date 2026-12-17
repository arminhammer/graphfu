Feature: Laying out a diagram from the command line

  Background:
    Given a file "a.d2" containing
      """
      web -> api: calls
      api -> db
      db: {shape: cylinder}
      """

  Scenario: A diagram is written as SVG to a folder that did not exist
    When I run graphfu layout a.d2 -o out/a.svg
    Then it succeeds
    And the file "out/a.svg" contains "<svg"

  Scenario: Without an output file the SVG goes to stdout
    When I run graphfu layout a.d2
    Then it succeeds
    And it prints "<svg"

  Scenario: The diagram is read from stdin
    When I pipe the text into graphfu layout - --format json
      """
      one -> two
      """
    Then it succeeds
    And it prints "two"

  Scenario: Geometry as JSON
    When I run graphfu layout a.d2 --format json -o a.json
    Then it succeeds
    And the file "a.json" contains "nodes"

  Scenario: A still PNG
    When I run graphfu layout a.d2 --format png --scale 1 -o a.png
    Then it succeeds
    And the file "a.png" is a still PNG

  Scenario: An animated PNG of an isometric and plan switch
    When I run graphfu layout a.d2 --projection switch --format apng --scale 0.5 --fps 5 -o a.png
    Then it succeeds
    And the file "a.png" is an animated PNG

  Scenario: Drawing options
    Given a file "kinds.json" containing
      """
      {"my/worker": {"like": "k8s/pod", "color": "grape"}}
      """
    When I run graphfu layout a.d2 --projection isometric --kinds kinds.json --no-hops --no-animations --no-ports --no-shadows --footprint 80 -o a.svg
    Then it succeeds
    And the file "a.svg" contains "<svg"

  Scenario: Every candidate drawing is saved
    When I run graphfu layout a.d2 --candidates cand -o a.svg
    Then it succeeds
    And it prints "candidates to cand"
    And the file "cand/candidates.json" contains "candidate-0.svg"

  Scenario: Candidates need the flat layout
    When I run graphfu layout a.d2 --candidates cand --format png
    Then it fails saying "--candidates writes SVG or JSON"

  Scenario: A missing input file is named
    When I run graphfu layout missing.d2
    Then it fails saying "failed to read missing.d2"

  Scenario: A scale must be positive
    When I run graphfu layout a.d2 --format png --scale 0
    Then it fails saying "--scale must be a positive number"

  Scenario: A Mermaid flowchart is recognised by its extension
    Given a file "m.mmd" containing
      """
      flowchart LR
        start --> stop
      """
    When I run graphfu layout m.mmd --format json
    Then it succeeds
    And it prints "stop"

  Scenario: Kubernetes manifests are recognised by their extension
    Given a file "k.yaml" containing
      """
      apiVersion: v1
      kind: Pod
      metadata:
        name: lonely
      spec:
        containers:
          - name: app
            image: nginx
      """
    When I run graphfu layout k.yaml --format json
    Then it succeeds
    And it prints "lonely"

  Scenario: A CloudFormation template is recognised by its content
    Given a file "t.json" containing
      """
      {"Resources": {"Jobs": {"Type": "AWS::SQS::Queue"}}}
      """
    When I run graphfu layout t.json --format json
    Then it succeeds
    And it prints "Jobs"

  Scenario: A Helm chart is rendered and drawn
    Given a file "chart/Chart.yaml" containing
      """
      apiVersion: v2
      name: tiny
      version: 0.1.0
      """
    And a file "chart/templates/cm.yaml" containing
      """
      apiVersion: v1
      kind: ConfigMap
      metadata:
        name: {{ .Release.Name }}-settings
      """
    When I run graphfu layout chart --release demo --format json
    Then it succeeds
    And it prints "demo-settings"

  Scenario: An icon pack is measured into a manifest
    When I run graphfu layout --icon-pack {repo}/assets/isometric/cloud-native-isometric-icons --write-icon-pack pack.json
    Then it succeeds
    And the file "pack.json" contains "icons"

  Scenario: Icons come from the icon pack
    Given a file "pack/thing.svg" containing
      """
      <svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64"/></svg>
      """
    And a file "i.d2" containing
      """
      a: {icon: thing}
      """
    When I run graphfu layout i.d2 --projection isometric --icon-pack pack -o i.svg
    Then it succeeds
    And the file "i.svg" contains "data:image/svg+xml;base64"

  Scenario: A cloud assembly is read with its nested stacks
    Given a file "cdk.out/manifest.json" containing
      """
      {"artifacts": {
        "Tree": {"type": "cdk:tree"},
        "Main": {"type": "aws:cloudformation:stack", "properties": {"templateFile": "Main.template.json"}},
        "Bare": {"type": "aws:cloudformation:stack"}
      }}
      """
    And a file "cdk.out/Main.template.json" containing
      """
      {"Resources": {"Child": {"Type": "AWS::CloudFormation::Stack", "Metadata": {
        "aws:asset:path": "Child.nested.template.json", "aws:cdk:path": "Main/Child.NestedStack/R"}}}}
      """
    And a file "cdk.out/Child.nested.template.json" containing
      """
      {"Resources": {"Inner": {"Type": "AWS::SQS::Queue"}}}
      """
    When I run graphfu layout cdk.out --format json
    Then it succeeds
    And it prints "Inner"

  Scenario: A folder of templates without a manifest
    Given a file "t/One.template.yaml" containing
      """
      Resources:
        Lone:
          Type: AWS::SQS::Queue
      """
    When I run graphfu layout t --format json
    Then it succeeds
    And it prints "Lone"

  Scenario: A folder without templates is refused
    Given a file "t/readme.txt" containing
      """
      nothing
      """
    When I run graphfu layout t --input-format cloudformation
    Then it fails saying "template"
