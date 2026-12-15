# Changelog

## 1.0.1 · December 15, 2026

- Added [macOS and Linux downloads](README.md#install-on-macos-or-linux) for ARM64 and x86_64, separate Docker images for Linux ARM64 and AMD64, and a combined [OCI image archive](docs/docker.md).
- Translated CLI help, diagnostics, progress messages, example charts, test output and project documentation into English.
- Added offline executable checks, a CLI language regression test and [platform test evidence](docs/validation.md).

### Upgrading from 1.0.0

The commands, YAML schema, S3 layout and release identities are unchanged. Existing charts can keep their names and deployment targets. The bundled examples moved from `examples/pedidos` to `examples/orders` and from `examples/tienda` to `examples/store`. Update paths in scripts that reference the sample directories. Keep using your existing release name when upgrading a deployed stack.

Scripts that match Spanish error or progress text should use exit codes and structured YAML instead. Previously stored history entries retain their original text. The [compatibility checks](evidence/compatibility.txt) compare both versions using the original example charts.

## 1.0.0 · December 15, 2026

First GitHub release, incorporating the milestones since 0.2.0.

- `test` checks the active revision, ECS tasks, ELBv2 target health and declarative GET probes with TLS, status and content checks.
- `upgrade --atomic` records failed attempts, restores a previous revision and verifies recovery. `resume` handles interrupted operations.
- `stage`, `traffic`, `promote` and `abort` support one blue/green or weighted canary candidate per release.
- `package`, `push`, `pull` and `dependency build` support private ECR, pinned OCI digests and chart composition.
- Declarative hooks run at specific stages of installation, update, rollback and removal.
- All first-party Rust targets forbid `unsafe_code`. YAML uses `serde-saphyr`.

### Upgrading from 0.2

Charts continue to use `kramecs.io/v1alpha1`. The new fields are optional. The S3 history layout and older snapshots remain readable. Avoid concurrent writes from different CLI versions because older clients may reject new fields. Review `diff` first and retain S3 versioning. Use explicit YAML types for ambiguous values.

## 0.2.0

Multiple services per release, owned or shared ALB listeners, host and path rules, CPU and memory scaling, and real container routing tests with Floci.

## 0.1.0

Standalone ECS Fargate client with YAML, MiniJinja, CloudFormation, S3 history and rollback.
