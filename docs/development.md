# Development and testing

Run commands from the repository root. The test environment used Rust 1.100, Docker Desktop on Apple Silicon, Floci 2.7.0 and AWS CLI v2. The CLI itself uses the AWS SDK for Rust. Integration tests use the AWS CLI as an independent client for setup and assertions.

## Build and test

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
export KRAMECS_BIN="$PWD/target/release/kramecs"
bash tests/platform.sh
```

For an extracted release, use `export KRAMECS_BIN="$PWD/bin/kramecs"`. Cargo forbids `unsafe_code` for all first-party targets. The executable and integration test also declare the restriction at their crate roots. YAML parsing uses `serde-saphyr`. Dependencies maintain their own compiler settings.

The [offline executable test](../tests/platform.sh) checks version, project creation, environment overrides, service and scaling counts, the ALB and the match between a dry run and its CloudFormation template. It packages the store chart twice and compares the bytes. Compare the three SHA-256 values across platforms to check the rendered manifest, stack and chart archive.

## Cross-compilation

For macOS, install the Apple developer tools. For Linux builds from Apple Silicon we used [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) 0.25.0 and Zig 0.15.2 on the shell path.

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl
cargo build --locked --release --target aarch64-apple-darwin
cargo build --locked --release --target x86_64-apple-darwin
cargo zigbuild --locked --release --target aarch64-unknown-linux-musl
cargo zigbuild --locked --release --target x86_64-unknown-linux-musl
```

Each binary is under `target/<target>/release/kramecs`. Test on a compatible system. Compiler, signature and path differences can change executable hashes. See [Docker packaging](docker.md#build-the-archives) to export both Linux binaries as runnable images.

## Integration tests

Run Docker suites one at a time on a trusted test engine. Install Bash, curl, jq, AWS CLI v2 and Docker with Linux containers. HTTPS tests also use OpenSSL 3. Default images are `floci/floci:2.7.0` and `python:3.12-slim`. The ECR test needs a registry and stops if it finds an existing Floci ECR data volume.

| Command | Coverage |
|---|---|
| `bash tests/floci.sh` | Simulated ECS, S3 concurrency, idempotency, shared listener and scaling |
| `bash tests/floci-http.sh` | Real tasks, target health, GET and POST routing, host filters and rollback |
| `bash tests/floci-http.sh --https` | The same requests over TLS, certificate checks and hostname rejection |
| `KRAMECS_EXTENDED=1 bash tests/floci-http.sh` | Controlled failures, hooks, recovery, blue/green, canary and resume |
| `bash tests/floci-registry.sh` | ECR and Docker Registry, immutable digests and subcharts |
| `bash tests/aws-offline.sh` | Local AWS sandbox template rehearsal |

The traffic suite gives Floci access to the Docker socket to start and stop tasks. It publishes only the emulator API and listener to dynamic loopback ports. It uses dummy credentials, a temporary configuration and in-memory state. The cleanup trap removes test containers and networks.

### Checking real traffic

The suite builds [a diagnostic service](../tests/http/server.py) and runs it separately for the API, frontend and worker. It confirms the target IPs and ports against Docker and checks the target groups for positive health before sending requests. The worker must have no target group.

Each request carries a unique ID. The script checks the responding container, method, path, query and body against the response and all three container logs. The fixed 404 must reach zero tasks. It tests the initial `/api/*` rule, changes it to `/v2/*` for `store.test`, verifies rejection of `other.test` and rolls back. The HTTPS suite compares the served certificate with the local ACM certificate, verifies the trust chain and rejects a different hostname before sending HTTP.

### Simulated ECS

The management suite can use the native Floci binary or a Docker container without a socket mount. The default local port is 14577. Set `FLOCI_TEST_PORT` to change it.

```bash
FLOCI_BIN=/path/to/floci-aws KRAMECS_BIN="$PWD/bin/kramecs" bash tests/floci.sh
```

The suite creates a versioned bucket and cluster, discovers networking fixtures and exercises single-service and multi-service releases. It rejects a stale S3 ETag, verifies the restored image through ECS, changes routes, capacity limits and replicas together and removes a second release sharing a listener. Synthetic 95% CPU and memory samples test separate scaling policies. Cleanup checks running tasks through `ListTasks` because inactive services can retain old counters in the emulator.

## Local binaries on Apple Silicon

With `python:3.12-slim` cached locally, the following commands use the [Floci release binaries](https://github.com/floci-io/floci/releases/tag/2.7.0). The script checks the Linux binary digest against the Docker engine architecture.

```bash
mkdir -p bin
base=https://github.com/floci-io/floci/releases/download/2.7.0
curl -fLSs --proto '=https' "$base/floci-aws-darwin-arm64" -o bin/floci-aws
echo '92942cac5540860f73e75cf34fb519bb0a86303425ddd991544e9d24c2d3e418  bin/floci-aws' | shasum -a 256 -c - &&
  chmod +x bin/floci-aws &&
  FLOCI_BIN="$PWD/bin/floci-aws" bash tests/floci.sh
curl -fLSs --proto '=https' "$base/floci-aws-linux-arm64" -o bin/floci-aws-linux-arm64
chmod +x bin/floci-aws-linux-arm64
export FLOCI_LINUX_BIN="$PWD/bin/floci-aws-linux-arm64"
KRAMECS_EXTENDED=1 bash tests/floci-http.sh
bash tests/floci-http.sh --https
```

For ECR with an ARM64 Docker engine, the following uses [Distribution Registry 3.0.0](https://github.com/distribution/distribution/releases/tag/v3.0.0) in a second local image.

```bash
mkdir -p bin/registry
curl -fLSs --proto '=https' https://github.com/distribution/distribution/releases/download/v3.0.0/registry_3.0.0_linux_arm64.tar.gz -o bin/registry/registry.tar.gz
echo '6c2ee1d135626fa42e0d6fb66a0e0f42e22439e5050087d04f4c5ff53655892e  bin/registry/registry.tar.gz' | shasum -a 256 -c - &&
  tar -xzf bin/registry/registry.tar.gz -C bin/registry registry &&
  REGISTRY_LINUX_BIN="$PWD/bin/registry/registry" bash tests/floci-registry.sh
```

The traffic scripts set `KRAMECS_TEST_ADDR` to the published loopback listener address. For HTTPS, `KRAMECS_TEST_HOST` provides a certificate name when the chart omits a host, and `KRAMECS_TEST_CA` points to a local PEM file. These overrides apply only to loopback targets.

## Source layout

| Module | Responsibility |
|---|---|
| [main.rs](../src/main.rs) | CLI parsing and release operations |
| [chart.rs](../src/chart.rs) | YAML, MiniJinja, validation and subchart composition |
| [stack.rs](../src/stack.rs) | CloudFormation, ALB, Fargate, logs and scaling |
| [aws.rs](../src/aws.rs) | SDK calls, identity, status, image pinning and wait logic |
| [history.rs](../src/history.rs) | S3 revisions, pending operations and recovery |
| [verify.rs](../src/verify.rs) | ECS state, target health, GET checks and hooks |
| [rollout.rs](../src/rollout.rs) | Candidates, routing weights and promotion |
| [oci.rs](../src/oci.rs) | Packaging, registry integrity, ECR and dependencies |

When changing persisted data, keep old revisions readable and add a compatibility test. Check resource identities after promotion and repeat the same upgrade to verify idempotency.
