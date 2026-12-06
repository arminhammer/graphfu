Feature: Networks are the floor
  A VPC is a container in its stack and its subnets are containers in the VPC. Whatever runs
  in exactly one subnet stands in it; route tables are the edges from subnets to the gateways
  they send traffic to; security group rules are edges between the groups, and from the
  Internet when a rule lets the world in.

  Background:
    Given the CDK example "application-load-balancer"
    When the stacks are drawn

  Scenario: NAT gateways stand in their public subnets, which route to the Internet gateway
    Then "LoadBalancerStack/VPC/PublicSubnet1/NATGateway" is inside "LoadBalancerStack/VPC/PublicSubnet1/Subnet"
    And "LoadBalancerStack/VPC/PublicSubnet1/Subnet" is inside "LoadBalancerStack/VPC"
    And "LoadBalancerStack/VPC/PublicSubnet1/Subnet" has an edge to "LoadBalancerStack/VPC/IGW" labeled "0.0.0.0/0"
    And "LoadBalancerStack/VPC/PrivateSubnet1/Subnet" has an edge to "LoadBalancerStack/VPC/PublicSubnet1/NATGateway" labeled "0.0.0.0/0"

  Scenario: A load balancer and its fleet span the subnets, so they stand in the VPC
    Then "LoadBalancerStack/LB/Resource" is inside "LoadBalancerStack/VPC"
    And "LoadBalancerStack/ASG/ASG" is inside "LoadBalancerStack/VPC"

  Scenario: Security group rules are edges
    Then the Internet reaches "LoadBalancerStack/LB/SecurityGroup" on "tcp 80"
    And "LoadBalancerStack/LB/SecurityGroup" has an edge to "LoadBalancerStack/ASG/InstanceSecurityGroup" labeled "tcp 80"

  Scenario: Without construct groups the same resources stand in the same network
    Given resources are not grouped by construct
    When the stacks are drawn
    Then everything with a subnet stands in it, and everything in a VPC stands in the VPC
