Feature: What belongs to what is inside it
  A REST API holds its methods, stage and authorizer; a service holds its task and the task
  its containers. Invocations are edges from whatever the permission lets call the function.

  Scenario: API Gateway
    Given the CDK example "api-gateway-lambda-token-authorizer"
    When the stacks are drawn
    Then "gateway-lambda-auth-stack/rest-api-gateway/Default/health/GET" is inside "gateway-lambda-auth-stack/rest-api-gateway/Resource"
    And "gateway-lambda-auth-stack/rest-api-gateway/Resource" has an edge to "gateway-lambda-auth-stack/operational-lambda/Resource" labeled "invokes"

  Scenario: A Fargate service on a cluster
    Given the CDK example "codepipeline-build-deploy"
    When the stacks are drawn
    Then "CodepipelineBuildDeployStack/FargateService/Service" is inside "CodepipelineBuildDeployStack/EcsCluster/Resource"
    And "CodepipelineBuildDeployStack/FargateTaskDef/Resource" is inside "CodepipelineBuildDeployStack/FargateService/Service"
    When the stacks are composed for the isometric view
    Then the ECS service "CodepipelineBuildDeployStack/FargateService/Service" is a chassis the task's containers stand on

  Scenario: Plain YAML templates with short intrinsic tags
    Given the template
      """
      AWSTemplateFormatVersion: '2010-09-09'
      Resources:
        Table:
          Type: AWS::DynamoDB::Table
        Role:
          Type: AWS::IAM::Role
        Policy:
          Type: AWS::IAM::Policy
          Properties:
            Roles: [!Ref Role]
            PolicyDocument:
              Statement:
                - Effect: Allow
                  Action: ['dynamodb:GetItem', 'dynamodb:PutItem']
                  Resource: !GetAtt Table.Arn
        Fn:
          Type: AWS::Lambda::Function
          Properties:
            Role: !GetAtt Role.Arn
            Environment:
              Variables:
                TABLE: !Ref Table
      """
    When the stacks are drawn
    Then every resource is drawn or folded into what it stands for
    And "Fn" has an edge to "Role" labeled "role"
    And "Role" has an edge to "Table" labeled "read/write"
    And "Fn" has an edge to "Table" labeled "env TABLE"
    And every reference between drawn resources is an edge, a placement or a membership
