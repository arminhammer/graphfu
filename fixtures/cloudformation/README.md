# CloudFormation fixtures

Templates written by `cdk synth` for the TypeScript apps of
[aws-samples/aws-cdk-examples](https://github.com/aws-samples/aws-cdk-examples) at commit
`185d0d39d9f94c4c02ba5345c1d88c6900cf246c` (aws-cdk-lib 2.262.1), one directory per example.
Regenerate with `mise run cfn-fixtures` (`scripts/synth-cdk-examples.sh`; needs node and npm).

Examples that need AWS credentials (context lookups), a container runtime (bundling) or are
broken upstream are left out: api-cors-lambda-crud-dynamodb, aws-codepipeline-ecs-lambda,
aws-transfer-sftp-server, cdkpipeline-ecs, ec2-instance, ec2-instance-connect-endpoint,
imagebuilder, postgres-lambda, quicksight, s3-kms-cross-account-replication,
secrets-manager-rotation, static-site. Samples without a `cdk.json` are not CDK apps.

The sample code is MIT-0 licensed by Amazon.
