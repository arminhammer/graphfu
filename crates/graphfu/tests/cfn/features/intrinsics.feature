Feature: Reading every form of CloudFormation reference

  Scenario: Attributes and substitutions, long form
    Given the template
      """
      {"Resources": {
        "Queue": {"Type": "AWS::SQS::Queue"},
        "Table": {"Type": "AWS::DynamoDB::Table"},
        "Topic": {"Type": "AWS::SNS::Topic"},
        "Fn": {"Type": "AWS::Lambda::Function", "Properties": {"Environment": {"Variables": {
          "A": {"Fn::GetAtt": "Queue.Arn"},
          "B": {"Fn::GetAtt": "Table"},
          "C": {"Fn::GetAtt": 7},
          "D": {"Fn::GetAtt": ["AWS::Region", "x"]},
          "E": {"Fn::Sub": ["${Topic.TopicName}/${Named}/${!Literal}/${AWS::Region}/${", {"Named": {"Ref": "Queue"}}]},
          "F": {"Fn::Sub": 7},
          "G": {"Ref": "AWS::Region"}
        }}}},
        "Odd": {"Type": "Thing"},
        "Own": {"Type": "Custom::Seed", "Properties": {"ServiceToken": {"Fn::GetAtt": ["Fn", "Arn"]}}}
      }}
      """
    When the stacks are drawn
    Then every edge connects two drawn things
    And "Fn" is connected to "Queue"
    And "Fn" is connected to "Table"
    And "Fn" is connected to "Topic"

  Scenario: Short YAML tags
    Given the template
      """
      Resources:
        Queue:
          Type: AWS::SQS::Queue
          Properties:
            DelaySeconds: 1.5
            MessageRetentionPeriod: 18446744073709551615
            Tags: [~, true, !GetAtt [Queue, Arn], !Condition Yes, !Join ["", [a]]]
            1: numbered
        Fn:
          Type: AWS::Lambda::Function
          Properties:
            Role: !GetAtt Queue.Arn
            Handler: !Ref Queue
      """
    When the stacks are drawn
    Then "Fn" is connected to "Queue"

  Scenario Outline: Imports name an export of another stack
    Given the template
      """
      --- first
      {"Resources": {"Queue": {"Type": "AWS::SQS::Queue"}},
       "Outputs": {"Out": {"Value": {"Ref": "Queue"}, "Export": {"Name": "<export>"}}}}
      --- second
      {"Resources": {"Fn": {"Type": "AWS::Lambda::Function",
        "Properties": {"Role": {"Fn::ImportValue": <import>}}}}}
      """
    When the stacks are drawn
    Then every edge connects two drawn things
    And "Fn" is connected to "Queue"

    Examples:
      | export  | import                                   |
      | shared  | "shared"                                 |
      | shared  | {"Fn::Sub": "shared"}                    |
      | shared  | {"Fn::Sub": ["shared", {}]}              |
      | a-b     | {"Fn::Join": ["-", ["a", "b"]]}          |
      | a-…     | {"Fn::Join": ["-", ["a", {"Ref": "x"}]]} |

  Scenario: An import that names nothing is left out
    Given the template
      """
      {"Resources": {"Fn": {"Type": "AWS::Lambda::Function",
        "Properties": {"Role": {"Fn::ImportValue": 7}, "Name": {"Fn::ImportValue": {"Fn::Join": 7}}}}}}
      """
    When the stacks are drawn
    Then every edge connects two drawn things

  Scenario: Stacks of the same name are numbered
    Given the template
      """
      --- same
      {"Resources": {"A": {"Type": "AWS::SQS::Queue"}}}
      --- same
      {"Resources": {"B": {"Type": "AWS::SQS::Queue"}}}
      """
    When the stacks are drawn
    Then the stack "same-2" is drawn
