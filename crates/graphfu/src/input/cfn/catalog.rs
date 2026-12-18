//! What each resource type is: how it is drawn, what it is folded into, and what it belongs to.

use graphfu_engine::NodeShape;

/// The AWS service category colors: `(fill, stroke)` of a flat drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Palette {
    /// Fill color.
    pub fill: &'static str,
    /// Stroke color.
    pub stroke: &'static str,
    /// Flat shape.
    pub shape: NodeShape,
}

const COMPUTE: (&str, &str) = ("#fff3e0", "#ed7100");
const STORAGE: (&str, &str) = ("#e8f5e9", "#3f8624");
const DATABASE: (&str, &str) = ("#e8eaf6", "#3b48cc");
const NETWORK: (&str, &str) = ("#f3e8ff", "#8c4fff");
const SECURITY: (&str, &str) = ("#fdecea", "#dd344c");
const INTEGRATION: (&str, &str) = ("#fce4ec", "#e7157b");
const MANAGEMENT: (&str, &str) = ("#fce4ec", "#b0084d");
const DEVTOOLS: (&str, &str) = ("#e3f2fd", "#2e6bd0");
const ANALYTICS: (&str, &str) = ("#ede7f6", "#8c4fff");
const OTHER: (&str, &str) = ("#f5f5f5", "#616161");

/// How a resource type is drawn flat.
#[must_use]
pub fn palette(kind: &str) -> Palette {
    let (fill, stroke) = match service(kind) {
        "Lambda"
        | "EC2"
        | "ECS"
        | "AutoScaling"
        | "Batch"
        | "ElasticBeanstalk"
        | "EKS"
        | "ApplicationAutoScaling"
        | "ImageBuilder" => COMPUTE,
        "S3" | "EFS" | "FSx" | "Backup" | "S3ObjectLambda" | "ECR" => STORAGE,
        "DynamoDB" | "RDS" | "Neptune" | "DocDB" | "ElastiCache" | "Redshift" | "MemoryDB" => {
            DATABASE
        }
        "ElasticLoadBalancingV2"
        | "ElasticLoadBalancing"
        | "CloudFront"
        | "Route53"
        | "Route53Resolver"
        | "ApiGateway"
        | "ApiGatewayV2"
        | "AppSync"
        | "Transfer" => NETWORK,
        "IAM" | "KMS" | "SecretsManager" | "Cognito" | "WAFv2" | "Inspector2" | "Inspector" => {
            SECURITY
        }
        "SNS" | "SQS" | "Events" | "StepFunctions" | "AmazonMQ" | "Pipes" | "Scheduler"
        | "MWAA" => INTEGRATION,
        "CloudWatch" | "Logs" | "SSM" | "CloudFormation" | "AppConfig" | "Config" => MANAGEMENT,
        "CodePipeline" | "CodeBuild" | "CodeCommit" | "CodeDeploy" | "Amplify" => DEVTOOLS,
        "OpenSearchServerless"
        | "OpenSearchService"
        | "Glue"
        | "Athena"
        | "QuickSight"
        | "Kinesis"
        | "Lex"
        | "Connect" => ANALYTICS,
        _ => OTHER,
    };
    let shape = match kind {
        "AWS::S3::Bucket"
        | "AWS::DynamoDB::Table"
        | "AWS::EFS::FileSystem"
        | "AWS::RDS::DBCluster"
        | "AWS::RDS::DBInstance"
        | "AWS::Neptune::DBCluster"
        | "AWS::Neptune::DBInstance"
        | "AWS::FSx::FileSystem"
        | "AWS::SQS::Queue" => NodeShape::Cylinder,
        "AWS::IAM::Role" | "AWS::IAM::User" | "AWS::IAM::Group" | "AWS::IAM::InstanceProfile" => {
            NodeShape::Person
        }
        "AWS::EC2::SecurityGroup" | "AWS::EC2::NetworkAcl" | "AWS::WAFv2::WebACL" => {
            NodeShape::Hexagon
        }
        "AWS::EC2::InternetGateway"
        | "AWS::EC2::NatGateway"
        | "AWS::EC2::VPCEndpoint"
        | "AWS::ElasticLoadBalancingV2::LoadBalancer"
        | "AWS::ElasticLoadBalancing::LoadBalancer"
        | "AWS::CloudFront::Distribution" => NodeShape::Parallelogram,
        "AWS::SNS::Topic" | "AWS::Events::Rule" | "AWS::Events::EventBus" => NodeShape::Cloud,
        _ if kind.starts_with("Custom::") || kind == "AWS::CloudFormation::CustomResource" => {
            NodeShape::Package
        }
        _ => NodeShape::Rectangle,
    };
    Palette {
        fill,
        stroke,
        shape,
    }
}

/// What a resource type is called in a drawing: `Lambda function` for `AWS::Lambda::Function`.
#[must_use]
pub fn kind_label(kind: &str) -> String {
    let known = match kind {
        "AWS::Lambda::Function" => "Lambda function",
        "AWS::Lambda::LayerVersion" => "Lambda layer",
        "AWS::Lambda::Version" => "Lambda version",
        "AWS::Lambda::Alias" => "Lambda alias",
        "AWS::S3::Bucket" => "S3 bucket",
        "AWS::DynamoDB::Table" => "DynamoDB table",
        "AWS::IAM::Role" => "IAM role",
        "AWS::IAM::InstanceProfile" => "Instance profile",
        "AWS::IAM::ManagedPolicy" => "IAM policy",
        "AWS::IAM::User" => "IAM user",
        "AWS::IAM::Group" => "IAM group",
        "AWS::EC2::Instance" => "EC2 instance",
        "AWS::EC2::SecurityGroup" => "Security group",
        "AWS::EC2::NatGateway" => "NAT gateway",
        "AWS::EC2::InternetGateway" => "Internet gateway",
        "AWS::EC2::LaunchTemplate" => "Launch template",
        "AWS::EC2::VPCEndpoint" => "VPC endpoint",
        "AWS::EC2::EIP" => "Elastic IP",
        "AWS::EC2::Volume" => "EBS volume",
        "AWS::AutoScaling::AutoScalingGroup" => "Auto scaling group",
        "AWS::ElasticLoadBalancingV2::LoadBalancer" => "Load balancer",
        "AWS::ElasticLoadBalancingV2::Listener" => "Listener",
        "AWS::ElasticLoadBalancingV2::TargetGroup" => "Target group",
        "AWS::ElasticLoadBalancing::LoadBalancer" => "Classic load balancer",
        "AWS::SNS::Topic" => "SNS topic",
        "AWS::SQS::Queue" => "SQS queue",
        "AWS::Events::Rule" => "EventBridge rule",
        "AWS::Events::EventBus" => "Event bus",
        "AWS::ApiGateway::RestApi" => "REST API",
        "AWS::ApiGateway::Method" => "API method",
        "AWS::ApiGateway::Stage" => "API stage",
        "AWS::ApiGatewayV2::Api" => "HTTP API",
        "AWS::StepFunctions::StateMachine" => "State machine",
        "AWS::Logs::LogGroup" => "Log group",
        "AWS::CloudWatch::Alarm" => "Alarm",
        "AWS::CloudWatch::Dashboard" => "Dashboard",
        "AWS::KMS::Key" => "KMS key",
        "AWS::SecretsManager::Secret" => "Secret",
        "AWS::ECS::Cluster" => "ECS cluster",
        "AWS::ECS::Service" => "ECS service",
        "AWS::ECS::TaskDefinition" => "ECS task",
        "AWS::ECR::Repository" => "ECR repository",
        "AWS::RDS::DBCluster" => "RDS cluster",
        "AWS::RDS::DBInstance" => "RDS instance",
        "AWS::Neptune::DBCluster" => "Neptune cluster",
        "AWS::Neptune::DBInstance" => "Neptune instance",
        "AWS::CloudFront::Distribution" => "CloudFront distribution",
        "AWS::CloudFormation::Stack" => "Nested stack",
        "AWS::CloudFormation::CustomResource" => "Custom resource",
        "AWS::CodePipeline::Pipeline" => "Pipeline",
        "AWS::CodeBuild::Project" => "CodeBuild project",
        "AWS::CodeCommit::Repository" => "CodeCommit repository",
        "AWS::AppSync::GraphQLApi" => "GraphQL API",
        "AWS::AppSync::Resolver" => "Resolver",
        "AWS::AppSync::DataSource" => "Data source",
        "AWS::Cognito::UserPool" => "User pool",
        "AWS::WAFv2::WebACL" => "Web ACL",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    if let Some(custom) = kind.strip_prefix("Custom::") {
        return format!("Custom {custom}");
    }
    let plain = kind.strip_prefix("AWS::").unwrap_or(kind);
    // `Route53Resolver::ResolverEndpoint` is a resolver endpoint of Route53Resolver.
    let (service, resource) = plain.split_once("::").unwrap_or(("", plain));
    let mut words = String::new();
    for (i, c) in resource.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            words.push(' ');
        }
        words.push(c);
    }
    let words = words.replace("D B ", "DB ");
    if service.is_empty() {
        words
    } else {
        format!("{service} {words}")
    }
}

/// The service namespace of a type: `Lambda` for `AWS::Lambda::Function`, `Custom` for
/// `Custom::Thing`.
#[must_use]
pub fn service(kind: &str) -> &str {
    let mut parts = kind.split("::");
    match (parts.next(), parts.next()) {
        (Some("AWS"), Some(service)) | (Some(service), _) => service,
        (None, _) => "",
    }
}

/// The isometric kind key a resource of `kind` is drawn as.
///
/// Keys are `aws/<service>` artwork (the AWS architecture icons) where AWS has one, and the
/// table entries of `graphfu-iso` (`aws/security-group`, `ecs/service`, …) for what it
/// has not: security groups, roles, gateways and the like.
#[must_use]
pub fn icon(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "AWS::EC2::Instance" => "aws/ec2",
        "AWS::EC2::SecurityGroup" => "aws/security-group",
        "AWS::EC2::InternetGateway" => "aws/internet-gateway",
        "AWS::EC2::NatGateway" | "AWS::EC2::EIP" => "aws/nat-gateway",
        "AWS::EC2::VPCEndpoint" | "AWS::EC2::VPC" => "aws/virtual-private-cloud",
        "AWS::EC2::LaunchTemplate" => "aws/ec2-image-builder",
        "AWS::EC2::Volume" => "aws/elastic-block-store",
        "AWS::IAM::Role" | "AWS::IAM::User" | "AWS::IAM::Group" | "AWS::IAM::InstanceProfile" => {
            "aws/iam-role"
        }
        "AWS::IAM::Policy" | "AWS::IAM::ManagedPolicy" => "aws/iam-policy",
        "AWS::Lambda::LayerVersion" => "aws/lambda",
        "AWS::S3::Bucket" | "AWS::S3::AccessPoint" | "AWS::S3ObjectLambda::AccessPoint" => {
            "aws/simple-storage-service"
        }
        "AWS::Logs::LogGroup" | "AWS::Logs::MetricFilter" => "aws/cloudwatch",
        "AWS::ElasticLoadBalancingV2::LoadBalancer" => "aws/application-load-balancer",
        "AWS::ElasticLoadBalancing::LoadBalancer" => "aws/classic-load-balancer",
        "AWS::ElasticLoadBalancingV2::Listener" | "AWS::ElasticLoadBalancingV2::TargetGroup" => {
            "aws/elastic-load-balancing"
        }
        "AWS::ECS::Service" => "ecs/service",
        "AWS::ECS::TaskDefinition" => "ecs/task",
        "AWS::CloudFormation::CustomResource" => "aws/custom-resource",
        "AWS::CloudFormation::Stack" => "aws/cloudformation",
        _ if kind.starts_with("Custom::") => "aws/custom-resource",
        _ => return service_icon(service(kind)),
    })
}

fn service_icon(service: &str) -> Option<&'static str> {
    Some(match service {
        "Lambda" => "aws/lambda",
        "S3" => "aws/simple-storage-service",
        "DynamoDB" => "aws/dynamodb",
        "IAM" => "aws/identity-and-access-management",
        "SNS" => "aws/simple-notification-service",
        "SQS" => "aws/simple-queue-service",
        "Events" | "Pipes" | "Scheduler" => "aws/eventbridge",
        "ApiGateway" | "ApiGatewayV2" => "aws/api-gateway",
        "StepFunctions" => "aws/step-functions",
        "Logs" | "CloudWatch" => "aws/cloudwatch",
        "EC2" => "aws/virtual-private-cloud",
        "ElasticLoadBalancingV2" | "ElasticLoadBalancing" => "aws/elastic-load-balancing",
        "RDS" => "aws/rds",
        "Neptune" => "aws/neptune",
        "DocDB" => "aws/documentdb",
        "ElastiCache" => "aws/elasticache",
        "Redshift" => "aws/redshift",
        "ECS" => "aws/elastic-container-service",
        "ECR" => "aws/elastic-container-registry",
        "EKS" => "aws/elastic-kubernetes-service",
        "CloudFront" => "aws/cloudfront",
        "Route53" | "Route53Resolver" => "aws/route-53",
        "CodePipeline" => "aws/codepipeline",
        "CodeBuild" => "aws/codebuild",
        "CodeCommit" => "aws/codecommit",
        "CodeDeploy" => "aws/codedeploy",
        "KMS" => "aws/key-management-service",
        "SecretsManager" => "aws/secrets-manager",
        "SSM" => "aws/systems-manager",
        "Cognito" => "aws/cognito",
        "AppSync" => "aws/appsync",
        "Amplify" => "aws/amplify",
        "AmazonMQ" => "aws/mq",
        "MWAA" => "aws/managed-workflows-for-apache-airflow",
        "Backup" => "aws/backup",
        "Batch" => "aws/batch",
        "Connect" => "aws/connect",
        "Lex" => "aws/lex",
        "FSx" => "aws/fsx",
        "EFS" => "aws/efs",
        "DirectoryService" => "aws/directory-service",
        "OpenSearchServerless" | "OpenSearchService" => "aws/opensearch-service",
        "WAFv2" => "aws/waf",
        "Transfer" => "aws/transfer-family",
        "AppConfig" => "aws/appconfig",
        "Inspector2" | "Inspector" => "aws/inspector",
        "AutoScaling" => "aws/ec2-auto-scaling",
        "ApplicationAutoScaling" => "aws/application-auto-scaling",
        "QuickSight" => "aws/quick",
        "ImageBuilder" => "aws/ec2-image-builder",
        "CertificateManager" => "aws/certificate-manager",
        "Glue" => "aws/glue",
        "Athena" => "aws/athena",
        "Kinesis" => "aws/kinesis",
        "KinesisFirehose" => "aws/data-firehose",
        "ElasticBeanstalk" => "aws/elastic-beanstalk",
        "Config" => "aws/config",
        "GuardDuty" => "aws/guardduty",
        "Bedrock" => "aws/bedrock",
        "CloudTrail" => "aws/cloudtrail",
        "CloudFormation" => "aws/cloudformation",
        _ => return None,
    })
}

/// A type that is not drawn as a node but becomes edges, or details of what it configures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fold {
    /// The resource says how two others are related: it is drawn as edges between them.
    Edges,
    /// The resource is a detail of the one it configures.
    Detail,
}

/// Whether resources of `kind` are folded, and into what.
#[must_use]
pub fn fold(kind: &str) -> Option<Fold> {
    Some(match kind {
        "AWS::EC2::SubnetRouteTableAssociation"
        | "AWS::EC2::Route"
        | "AWS::EC2::SecurityGroupIngress"
        | "AWS::EC2::SecurityGroupEgress"
        | "AWS::Lambda::Permission"
        | "AWS::Lambda::EventSourceMapping"
        | "AWS::SNS::Subscription"
        | "AWS::IAM::Policy"
        | "AWS::S3::BucketPolicy"
        | "AWS::SQS::QueuePolicy"
        | "AWS::SNS::TopicPolicy"
        | "AWS::ApplicationAutoScaling::ScalingPolicy"
        | "AWS::AutoScaling::ScalingPolicy" => Fold::Edges,
        "AWS::EC2::RouteTable"
        | "AWS::EC2::VPCGatewayAttachment"
        | "AWS::EC2::VPCDHCPOptionsAssociation"
        | "AWS::EC2::DHCPOptions"
        | "AWS::KMS::Alias"
        | "AWS::ApiGateway::Resource"
        | "AWS::ApiGateway::Deployment"
        | "AWS::ApiGatewayV2::Deployment"
        | "AWS::ApiGateway::Account"
        | "AWS::AppSync::GraphQLSchema"
        | "AWS::SecretsManager::SecretTargetAttachment" => Fold::Detail,
        _ => return None,
    })
}

/// A resource that belongs to another: what it refers to through `path` is its parent, which is
/// then drawn as a container holding it.
///
/// `(kind, path)` is matched by the type and the end of the property path of the reference.
const MEMBERS: &[(&str, &str)] = &[
    ("AWS::ApiGateway::Method", "/RestApiId"),
    ("AWS::ApiGateway::Stage", "/RestApiId"),
    ("AWS::ApiGateway::Authorizer", "/RestApiId"),
    ("AWS::ApiGateway::UsagePlan", "/RestApiId"),
    ("AWS::ApiGatewayV2::Route", "/ApiId"),
    ("AWS::ApiGatewayV2::Integration", "/ApiId"),
    ("AWS::ApiGatewayV2::Stage", "/ApiId"),
    ("AWS::ApiGatewayV2::Authorizer", "/ApiId"),
    ("AWS::AppSync::Resolver", "/ApiId"),
    ("AWS::AppSync::DataSource", "/ApiId"),
    ("AWS::AppSync::FunctionConfiguration", "/ApiId"),
    ("AWS::AppSync::ApiKey", "/ApiId"),
    ("AWS::ElasticLoadBalancingV2::Listener", "/LoadBalancerArn"),
    ("AWS::ElasticLoadBalancingV2::ListenerRule", "/ListenerArn"),
    ("AWS::Neptune::DBInstance", "/DBClusterIdentifier"),
    ("AWS::RDS::DBInstance", "/DBClusterIdentifier"),
    ("AWS::Lex::BotVersion", "/BotId"),
    ("AWS::Lex::BotAlias", "/BotId"),
    ("AWS::Backup::BackupSelection", "/BackupPlanId"),
    ("AWS::AppConfig::Environment", "/ApplicationId"),
    ("AWS::AppConfig::ConfigurationProfile", "/ApplicationId"),
    (
        "AWS::AppConfig::HostedConfigurationVersion",
        "/ApplicationId",
    ),
    ("AWS::AppConfig::Deployment", "/ApplicationId"),
    ("AWS::CodeDeploy::DeploymentGroup", "/ApplicationName"),
    ("AWS::Amplify::Branch", "/AppId"),
    ("AWS::Cognito::UserPoolClient", "/UserPoolId"),
    ("AWS::Lambda::Version", "/FunctionName"),
    ("AWS::Lambda::Alias", "/FunctionName"),
    (
        "AWS::Route53Resolver::FirewallRuleGroupAssociation",
        "/FirewallRuleGroupId",
    ),
    (
        "AWS::Route53Resolver::ResolverQueryLoggingConfigAssociation",
        "/ResolverQueryLogConfigId",
    ),
    ("AWS::Connect::ContactFlow", "/InstanceArn"),
    ("AWS::Connect::PhoneNumber", "/TargetArn"),
    ("AWS::Connect::IntegrationAssociation", "/InstanceId"),
    ("AWS::ECS::Service", "/Cluster"),
    ("AWS::ECS::ClusterCapacityProviderAssociations", "/Cluster"),
];

/// Whether a resource of `kind` belongs to what its reference at `path` names.
#[must_use]
pub fn is_member(kind: &str, path: &str) -> bool {
    MEMBERS.iter().any(|(k, p)| *k == kind && *p == path)
}

/// Types that are zones of the network: drawn as containers holding what is placed in them.
#[must_use]
pub fn is_vpc(kind: &str) -> bool {
    kind == "AWS::EC2::VPC"
}

/// A subnet.
#[must_use]
pub fn is_subnet(kind: &str) -> bool {
    kind == "AWS::EC2::Subnet"
}

/// The property a path names: its last segment, or the one before it when that only says what
/// is read of the value (`/IamInstanceProfile/Arn`).
#[must_use]
pub fn property(path: &str) -> &str {
    let mut segments = path.rsplit('/');
    let last = segments.next().unwrap_or("");
    if matches!(
        last,
        "Arn" | "Id" | "Name" | "Ref" | "Arns" | "Ids" | "Names" | "Value"
    ) && let Some(before) = segments.next().filter(|s| !s.is_empty())
    {
        return before;
    }
    last
}

/// A property that names the subnets a resource runs in.
#[must_use]
pub fn is_subnet_property(path: &str) -> bool {
    matches!(
        property(path),
        "SubnetId" | "SubnetIds" | "Subnets" | "VPCZoneIdentifier" | "SubnetMappings"
    )
}

/// A property that names the role a resource acts as.
#[must_use]
pub fn is_role_property(path: &str) -> bool {
    matches!(
        property(path),
        "Role"
            | "RoleArn"
            | "Roles"
            | "ExecutionRoleArn"
            | "TaskRoleArn"
            | "ServiceRole"
            | "ServiceRoleArn"
            | "RoleARN"
            | "IamInstanceProfile"
            | "InstanceProfileName"
            | "ExecutionRole"
            | "ServiceRoleName"
    )
}

/// The label of an edge for a reference through `path` that no rule gives a name: the last
/// property, without `Arn`/`Id`/`Name`, as lowercase words. Environment variables are
/// `env NAME`.
#[must_use]
pub fn property_label(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let [.., "Environment", "Variables", name] = segments.as_slice() {
        return format!("env {name}");
    }
    if segments.is_empty() {
        return String::new();
    }
    let last = property(path);
    let stem = ["Arns", "Arn", "Ids", "Id", "Names", "Name", "ARNs", "ARN"]
        .iter()
        .find_map(|suffix| last.strip_suffix(suffix).filter(|s| !s.is_empty()))
        .unwrap_or(last);
    let mut words = String::new();
    for (i, c) in stem.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            words.push(' ');
        }
        words.push(c.to_ascii_lowercase());
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_words_of_the_property() {
        assert_eq!(property_label("/Environment/Variables/TABLE"), "env TABLE");
        assert_eq!(property_label("/TargetGroupArn"), "target group");
        assert_eq!(property_label("/Code/S3Bucket"), "s3 bucket");
        assert_eq!(property_label("/QueueUrl"), "queue url");
    }

    #[test]
    fn services_and_icons() {
        assert_eq!(service("AWS::Lambda::Function"), "Lambda");
        assert_eq!(service("Custom::Thing"), "Custom");
        assert_eq!(icon("AWS::Lambda::Function"), Some("aws/lambda"));
        assert_eq!(icon("Custom::LogRetention"), Some("aws/custom-resource"));
        assert_eq!(icon("AWS::Nope::Thing"), None);
        assert!(is_member("AWS::ApiGateway::Method", "/RestApiId"));
        assert!(!is_member("AWS::ApiGateway::Method", "/Other"));
    }
}
