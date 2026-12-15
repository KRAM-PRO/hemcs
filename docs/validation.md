# Release validation for v1.0.1

On December 15, 2026, we ran the four CLI binaries on an Apple Silicon Mac with Docker Desktop, Floci 2.7.0 and dummy credentials. [Test instructions](development.md) and [selected log entries](../evidence/) are available in the repository. The log excerpts omit local paths, session data and ephemeral container IDs.

## Platform matrix

| CLI | Execution environment | Offline chart checks | HTTP requests | HTTPS requests |
|---|---|---|---|---|
| macOS ARM64 | Native | Passed | 15/15 | 15/15 |
| macOS x86_64 | Rosetta | Passed | 15/15 | 15/15 |
| Linux ARM64 | Docker on ARM64 | Passed | 15/15 | 15/15 |
| Linux AMD64 | Docker with architecture translation | Passed | 15/15 | 15/15 |

All four executables produced identical SHA-256 values for the store manifest, CloudFormation stack and chart archive. See [binary and output hashes](../evidence/platforms.txt). To verify compressed downloads, use the [release checksums](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/SHA256SUMS).

The two single-platform Docker archives and the combined OCI archive passed [image import and execution checks](../evidence/docker.txt). Both architectures ran with networking disabled, a read-only filesystem and a non-root user. The rendered stack matched the native CLI output byte for byte.

We also used the imported multi-platform image as the deployment client for a full install, route update, rollback and uninstall. The ARM64 image passed 15 HTTP probes. The AMD64 image passed 15 HTTPS probes, including verification of the certificate name.

## Integration coverage

| Area | Observed result |
|---|---|
| [Rust](../evidence/rust.txt) | 11 unit tests and 17 CLI tests passed, including English help, errors and parseable YAML. Formatting and Clippy passed |
| [Compatibility](../evidence/compatibility.txt) | Both original charts rendered identical manifests and stacks on 1.0.0 and 1.0.1 in dev and prod |
| CloudFormation | cfn-lint 1.63.0 validated orders, store dev, store prod and the offline AWS sandbox example |
| [Simulated ECS](../evidence/floci.txt) | Idempotency, rejected stale S3 write, rollback, service addition, shared listener and cleanup |
| [HTTP](../evidence/http.txt) | API and web targets matched task addresses. The worker stayed outside the ALB. The extended suite reached revision 19 |
| [HTTPS](../evidence/https.txt) | Verified the trust chain and certificate fingerprint, rejected an unrelated hostname before and after rollback |
| [OCI registry](../evidence/ecr.txt) | Pushed and pulled through Floci ECR and Distribution Registry. Repeated push skipped the write. A wrong digest failed |
| Composition | A parent and a three-service subchart rendered four services. Dependency verification detected a local edit |

For each platform, Floci started real application containers in Docker. Linux clients ran in a separate container sharing Floci's network namespace. The test driver sent 120 requests in total through the published ALB listener, checking request IDs against the application logs. The scenarios included switching the API from `/api/*` to `/v2/*`, rejecting the wrong host and restoring the original rule.

## Recovery and traffic experiments

The extended suite, registry tests and simulated management tests used the macOS ARM64 CLI.

- A failing target health check caused `test` to fail. Restoring the health path allowed the target to recover.
- An API returning 503 and a wrong service returning 200 both triggered automatic recovery. The suite checked the active revision and the recovery record.
- A pre-upgrade hook blocked a change. A failed post-upgrade hook triggered verified rollback.
- Disconnecting the client during verification left an operation pending. `resume` confirmed it without resubmitting the update.
- The suite aborted one blue/green deployment, promoted another and restored the original version after promotion.
- With a 40% canary weight, 36 of 80 additional requests reached the candidate and 44 reached the stable service. Routing is probabilistic. The check requires both versions to receive traffic.

## Scope

TLS terminated at the Floci ALB. The scaling test used synthetic CloudWatch metrics for CPU and memory. Application-specific images, AWS networking and permissions, sustained load and Fargate recovery times still need a separate [AWS sandbox exercise](aws.md).
