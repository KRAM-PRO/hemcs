# kramecs user guide

A chart describes one or more Linux services on ECS Fargate. A release combines those services in one CloudFormation stack, tracks its revisions in S3 and rolls back the stack as a unit. The CLI runs on [macOS, Linux or Docker](../README.md#install-on-macos-or-linux).

## First chart

Run the examples from the root of the extracted archive. A source checkout needs a [local build](../README.md#build-from-source) first.

```bash
./bin/kramecs -C examples/orders lint
./bin/kramecs -C examples/orders template --manifest
./bin/kramecs -C examples/orders template --env prod --set replicas=4
./bin/kramecs -C examples/orders deploy orders --dry-run
./bin/kramecs create my-api
```

`create` writes a new directory. Use `create my-store --multi` for a chart with routes and scaling policies.

```text
my-api/
├── Chart.yaml             # Chart name, API and version
├── kramecs.yaml           # Deployment targets, network and roles
├── values.yaml            # Defaults
├── values-dev.yaml
├── values-prod.yaml
└── templates/
    └── service.yaml       # Jinja template for a Service document
```

`-C` selects a chart directory. The default is the current directory. `--env` defaults to `dev`. Paths passed to `--config` and `-f` are relative to the directory you run the command from. Use `--config` to keep your deployment targets outside the chart.

## Values and templates

Later entries take precedence. Maps merge recursively. Arrays and scalar values replace earlier values.

1. `values.yaml` and then `values-<environment>.yaml` when present.
2. Files supplied with `-f`, in command-line order.
3. `--set path=value` for values parsed as YAML.
4. `--set-string path=text` for literal strings.

For example, save this as `team.yaml` and run `./bin/kramecs -C examples/orders template --manifest -f team.yaml`.

```yaml
replicas: 2
cpu: 512
memory: 1024
environment:
  LOG_LEVEL: warn
secrets:
  DB_PASSWORD: arn:aws:ssm:eu-west-1:123456789012:parameter/orders/db
```

Templates can read `{{ release }}`, `{{ env }}`, `{{ chart.version }}` and `{{ values.replicas }}`. MiniJinja supports loops and conditionals. Use `tojson` to quote strings and encode maps in YAML. Undefined variables fail rendering. Unused values have no effect on the generated resources. Existing Helm charts require conversion from Go templates to MiniJinja and the `kramecs.io/v1alpha1` schema.

**Use secret references.** Effective values are saved in S3 and visible through `get`. Keep passwords out of plain environment variables, command arguments and values files. Put Secrets Manager or Parameter Store ARNs in `secrets` and grant the execution role access to them.

A `Service` defines one container and one TCP port. `lint` checks the local schema, names, Fargate resource sizes, replicas, role references, subnet and security group IDs, routes, scaling policies and secret references. The deployment checks resource availability and permissions separately.

## Multiple services

The [store example](../examples/store/values.yaml) has an API, a web frontend and a background worker. Replace the sample worker image with your own consumer.

```bash
./bin/kramecs -C examples/store lint
./bin/kramecs -C examples/store template --manifest
./bin/kramecs -C examples/store template --env prod
./bin/kramecs -C examples/store deploy store --dry-run --set services.worker.replicas=2
```

The [Jinja template](../examples/store/templates/services.yaml) emits one YAML document per entry in `services`. This is the API configuration.

```yaml
services:
  api:
    image: nginxdemos/hello:plain-text
    cpu: 256
    memory: 512
    replicas: 1
    port: 80
    ingress:
      priority: 10
      path: /api/*
      healthCheckPath: /
      gracePeriodSeconds: 30
    autoscaling:
      min: 1
      max: 4
      targetCPU: 60
      scaleOutCooldown: 60
      scaleInCooldown: 180
```

Add a map entry to create another service. Assign `null` to its key in the environment file to exclude it. An upgrade that excludes a service removes it from the stack. Review `diff` first.

You can split services across `templates/*.yaml` or `*.yml` and separate documents with `---`. Choose a stable, unique `metadata.name` for each service. Renaming a service changes its resource identity. `template --manifest` prints Service documents. `template` prints the combined stack. Direct submission to CloudFormation allows 51,200 bytes. kramecs reserves a small margin for revision metadata.

## Load balancing and routes

For an environment with routes, add `alb` alongside `cluster` in [kramecs.yaml](../examples/store/kramecs.yaml). To create a load balancer owned by this release, supply the VPC, subnets and security groups.

```yaml
alb:
  vpcId: vpc-aaaaaaaa
  scheme: internal
  subnets: [subnet-aaaaaaaa, subnet-bbbbbbbb]
  securityGroups: [sg-aaaaaaaa]
```

The default listener uses HTTP on port 80. Supply `certificateArn` for an ACM certificate to use HTTPS on 443. Override the listener port with `port`. The default scheme is `internal`. For a public load balancer choose `internet-facing` and public subnets. Choose subnets in at least two availability zones within the same VPC. Configure security group rules for clients to reach the listener and for the ALB to reach the task port.

To share an existing listener, provide just the following fields.

```yaml
alb:
  vpcId: vpc-aaaaaaaa
  listenerArn: arn:aws:elasticloadbalancing:eu-west-1:123456789012:listener/app/store/0123456789abcdef/0123456789abcdef
```

Each `ingress` creates an ALB rule and an HTTP target group of type `ip`. A request must match `path` and the optional `host`. The original path reaches the container. Health checks accept 200–399 at `healthCheckPath`. `gracePeriodSeconds` gives tasks time to start. A service without `ingress` stays off the ALB.

Priorities range from 1 to 50,000. Lower numbers run first. Reserve free priorities on shared listeners. `lint` checks duplicate priorities and host/path pairs within the chart. To swap two occupied priorities, first move one rule to a free priority in an intermediate revision.

| Request in the development chart | Destination |
|---|---|
| `/api/` or `/api/products/42` | API at priority 10 |
| `/api`, `/apiary`, `/` or `/worker/job` | Web at priority 100 |
| Request matching no rule on a release-owned listener | Fixed 404 from the ALB |

The slash after `api` matters. The worker has no route. Removing a release that borrows a listener removes only its own rules and target groups from that load balancer. Keep the owner running while other releases use it.

## Autoscaling

`autoscaling` creates a scalable target and one target-tracking policy per metric. Supply `targetCPU`, `targetMemory` or both, using whole percentages from 1 to 100. Capacity must satisfy `1 ≤ min ≤ replicas ≤ max ≤ 5000`. Default cooldowns are 60 seconds for scale-out and 300 for scale-in.

`replicas` sets initial capacity. With autoscaling enabled, an unrelated update that leaves `replicas` unchanged preserves the live desired count. A rollback restores the configured routes and policies. Actual capacity can vary with load. To return to fixed capacity, remove `autoscaling` and set `replicas`.

`status` shows the listener ARN, the DNS name of a release-owned load balancer and ECS task counts. Single-service releases use the `ecs` key. Multi-service releases use `services`.

## Deployment targets

The sample `dev` environment uses a local emulator. Start with the [isolated Floci tests](development.md#integration-tests) to provision temporary fixtures automatically. For a persistent target, edit a local copy of `kramecs.yaml` and select it with `--config`.

- Each target needs a quoted 12-digit account ID, region, cluster, versioned state bucket in the same account and region, execution role, subnets and security groups. `taskRoleArn` grants application permissions. kramecs checks the account through STS.
- For Floci, supply an HTTP loopback IP endpoint with a port. The client uses dummy credentials. For AWS, omit `endpoint` and use a profile or the SDK credential chain.
- Provision the cluster, network, roles and private S3 bucket in advance. Provide connectivity to image registries, CloudWatch Logs and application dependencies. `publicIp` defaults to `false`.
- In AWS, kramecs uses `ecr:DescribeImages` to pin private ECR tags in the target region. For other registries use `image.digest` in `orders` or `repository@sha256:<64 hex digits>` in `services.<name>.image` for `store`. Local examples can use tags.
- Each service receives a task definition, ECS service and log group. Log groups survive stack deletion and retain events for 14 days. Review the [sandbox checklist](aws.md) before using a real account.

## Release lifecycle

With a configured target, run the following from the project root. `plan` and `diff` read remote state. The install, upgrade, rollback and uninstall steps change it.

```bash
./bin/kramecs -C my-api plan orders
./bin/kramecs -C my-api install orders
./bin/kramecs -C my-api upgrade orders --set replicas=2
./bin/kramecs -C my-api status orders
./bin/kramecs -C my-api history orders
./bin/kramecs -C my-api get orders 1
./bin/kramecs -C my-api rollback orders 1 --dry-run
./bin/kramecs -C my-api rollback orders 1
./bin/kramecs -C my-api uninstall orders --yes
```

`deploy` is shorthand for `upgrade --install`. Values apply to one invocation. Put lasting overrides in the environment YAML. `template` and dry runs of `install`, `upgrade` and `deploy` work offline and may show unresolved tags. `rollback --dry-run` reads remote history. The CLI writes structured YAML to stdout and progress to stderr.

## History and recovery

The account, region, cluster, environment, release name and bucket identify the release. Preserve the same bucket for its lifetime. kramecs does not adopt external stacks. `plan` compares proposed resources with the active S3 revision and reports changed paths. Its comparison covers recorded state and does not perform full drift detection or create CloudFormation Change Sets.

The object at `kramecs/v1/<account>/<region>/<cluster>/<environment>/<release>/history.yaml` holds effective values, manifests, templates, revisions and outcomes. Conditional writes reserve a pending revision and reject conflicting writers. Every update rewrites the full history. Restrict access to the prefix and plan retention for S3 object versions.

An unchanged deployment consumes no revision. Rolling deployments enable the ECS circuit breaker. A revision completes after the stack settles and all services are active on the expected task definitions, running their desired counts with no pending tasks. Scaled services must also stay within configured bounds.

A manual rollback applies the saved template as a new revision. External data, migrations, deleted images and old values of rotated secrets require separate recovery.

After an interruption, check `status` and CloudFormation events. `resume orders` waits for the outcome without resubmitting the request. Set `--timeout` in seconds. Use `resume orders --retry` only after confirming the request never applied. `resume orders --abandon` closes an unapplied attempt after verifying the previous stack state. Wait for any other writer to finish first. If initial creation ends in `ROLLBACK_COMPLETE`, inspect the failure and remove the failed stack with `uninstall --yes` before reinstalling.

See [deployment strategies](deployments.md) for automatic recovery and traffic shifting, or [OCI charts](charts.md) for packaging and dependencies.
