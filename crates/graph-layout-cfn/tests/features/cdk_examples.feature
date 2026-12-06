Feature: The CDK examples
  The TypeScript apps of aws-samples/aws-cdk-examples, synthesized by `cdk synth`: what is in
  the templates is what is drawn. The network is the floor resources stand on, what belongs to
  a thing is inside it, and permissions, routes and security group rules are edges rather than
  resources of their own.

  Scenario Outline: <example> is drawn completely
    Given the CDK example "<example>"
    When the stacks are laid out
    Then every resource is drawn or folded into what it stands for
    And every edge connects two drawn things
    And every reference between drawn resources is an edge, a placement or a membership
    And everything with a subnet stands in it, and everything in a VPC stands in the VPC
    And every resource type has an isometric icon
    And every drawn kind is known to the icon registry
    And every node and edge is placed
    And no two nodes overlap
    When the stacks are composed for the isometric view
    Then every drawn kind is known to the icon registry

    Examples:
      | example |
      | airflow-lambda-dynamodb-approval |
      | amazon-mq-rabbitmq-lambda |
      | amplify-console-app |
      | api-gateway-async-lambda-invocation |
      | api-gateway-lambda-token-authorizer |
      | api-gateway-parallel-step-functions |
      | api-websocket-lambda-dynamodb |
      | apigw-streaming-lambda-bedrock |
      | appconfig-hosted-lambda |
      | application-load-balancer |
      | appsync-graphql-dynamodb |
      | appsync-graphql-eventbridge |
      | appsync-graphql-http |
      | appsync-graphql-typescript-resolver |
      | aspects |
      | backup-s3 |
      | batch-ecr-openmp |
      | classic-load-balancer |
      | cloudfront-functions |
      | codepipeline-build-deploy |
      | codepipeline-glue-deploy |
      | codewhisperer-cloudwatch |
      | cognito-api-lambda |
      | connect-cdk |
      | custom-logical-names |
      | custom-resource |
      | custom-resource-provider |
      | ddb-stream-lambda-sns |
      | ec2-ssm-local-zone |
      | eventbridge-lambda |
      | fsx-ad |
      | http-proxy-apigateway |
      | inspector2 |
      | lambda-api-ci |
      | lambda-cloudwatch-dashboard |
      | lambda-cron |
      | lambda-durable-bedrock |
      | lambda-layer |
      | lambda-manage-s3-event-notification |
      | lambda-provisioned-concurrency-autoscaling |
      | lexbot |
      | my-widget-service |
      | neptune-to-opensearch-serverless |
      | neptune-with-vpc |
      | r53-resolver |
      | rekognition-lambda-s3-trigger |
      | resource-overrides |
      | route53-resolver-dns-firewall |
      | s3-object-lambda |
      | s3-sns-lambda-chain |
      | s3-vectors-lambda-bedrock |
      | ssm-document-association |
      | static-site-basic |
      | stepfunction-external-definition |
      | stepfunctions-job-poller |
      | waf |
