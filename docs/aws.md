# AWS sandbox checklist

The remote exercise is pending. This page separates the offline rehearsal from commands that access an AWS account.

## Rehearse offline

Run the following from the project root. The script runs `lint`, renders the template and compares it with `upgrade --atomic --dry-run`. It also runs `cfn-lint` when installed.

```bash
bash tests/aws-offline.sh
```

Copy [kramecs.example.yaml](../examples/aws-sandbox/kramecs.example.yaml) and [values.example.yaml](../examples/aws-sandbox/values.example.yaml) to local files. Git ignores `*.local.yaml` files. Replace the sample identifiers, names and images with the intended sandbox resources before remote use.

```bash
cp examples/aws-sandbox/kramecs.example.yaml target.local.yaml
cp examples/aws-sandbox/values.example.yaml values.local.yaml
bash tests/aws-offline.sh target.local.yaml values.local.yaml
```

The example expects an environment named `sandbox`, three services and a release-owned HTTPS ALB in `eu-west-1`. Adjust the script's assertions and region for other configurations.

## Review prerequisites

- Confirm the account, profile, region, budget, test duration and cleanup owner. Use a dedicated test environment.
- Prepare an ECS cluster, execution and application roles, private regional ECR repositories and a private versioned S3 bucket. Images must serve the configured paths.
- Check the internal ALB subnets in distinct availability zones, security group rules and an issued ACM certificate covering the test hosts. Verify access from the test client to the listener and from tasks to the registry and logs.
- Review CloudFormation access, permissions for stack resources and passing roles, ECS and ELBv2 reads, ECR image lookup and access to the state prefix. Check service-linked roles for ECS and Application Auto Scaling. Chart distribution also needs ECR layer and manifest operations.
- For a shared listener, reserve chart priorities and two additional priorities for progressive delivery. Restrict who can submit the preview headers.

## Remote exercise

**These commands access AWS and can incur charges.** Run them only during an authorized sandbox exercise. Check the target identity and inspect the proposed differences first.

```bash
kramecs_sandbox() {
  ./bin/kramecs -C examples/store --config target.local.yaml --env sandbox "$@"
}
kramecs_sandbox diff store-sandbox -f values.local.yaml
```

After reviewing the plan, install the release and check its tasks, routes and certificates.

```bash
kramecs_sandbox install store-sandbox -f values.local.yaml
kramecs_sandbox status store-sandbox
kramecs_sandbox test store-sandbox
kramecs_sandbox history store-sandbox
```

Record the baseline revision and digests. Test an update with `upgrade --atomic`, followed by a controlled failed check. Verify the failed attempt and recovery in history and run `test` again. Follow the [rollout guide](deployments.md) for a blue/green or canary transition. Use a bounded load test to measure scaling, service availability, recovery time and the return to idle capacity.

## Clean up

Recheck the account and release before the planned removal.

```bash
kramecs_sandbox uninstall store-sandbox --yes
kramecs_sandbox status store-sandbox
kramecs_sandbox history store-sandbox
```

Review retained S3 versions, log groups, images, charts and any infrastructure provisioned outside the stack. Confirm final inventory and costs. Keep a record of the results without credentials or secret values.
