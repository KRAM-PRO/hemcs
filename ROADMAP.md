# kramecs roadmap

**[v1.0.1](https://github.com/KRAM-PRO/hemcs/releases/tag/v1.0.1)** ships an English CLI and documentation, four native downloads and Docker images for Linux ARM64 and AMD64. [Validation results](docs/validation.md) cover the release artifacts, deployment workflows and local traffic tests.

## Delivered milestones

The first GitHub release combined the development milestones from 0.3 through 1.0.

| Milestone | Delivered functionality |
|---|---|
| 0.1 | Rust CLI, YAML, Jinja, deployment targets, S3 history and rollback |
| 0.2 | Multiple services, owned or shared ALB, CPU and memory scaling, HTTP and HTTPS tests |
| 0.3 | `test`, health checks and `upgrade --atomic` with verified recovery |
| 0.4 | Blue/green, weighted canary, promotion, cancellation and rollback |
| 0.5 | Reproducible chart packaging and OCI distribution through ECR |
| 0.6 | Local and OCI dependencies, per-subchart overrides and declarative hooks |
| 1.0.0 | Interruption recovery, integrity tests, project documentation and initial macOS ARM64 binary |
| 1.0.1 | English interface and examples, macOS and Linux on ARM64 and x86_64, Docker and multi-platform OCI archives |

## Next validation milestone

The [AWS sandbox procedure](docs/aws.md) and offline fixtures are ready. The remote exercise awaits authorization. Its goals are to verify least-privilege permissions, test the target network with application images, observe scaling under load and measure availability, recovery time and cost.

## Current limits

Traffic weights advance manually. Hooks support HTTP GET checks. Private ECR is the supported remote chart registry. The chart version and CLI version follow separate release cycles.
