# kramecs

Deploy an API, a web frontend and a background worker to Amazon ECS on Fargate from a single YAML chart. **kramecs** is a standalone Rust CLI with Jinja templates, environment overrides and release history. Each release owns a CloudFormation stack. You can roll back its services, routes and scaling policies together.

[Download v1.0.1](https://github.com/KRAM-PRO/hemcs/releases/tag/v1.0.1) · [User guide](docs/guide.md) · [Deployment strategies](docs/deployments.md) · [Roadmap](ROADMAP.md) · [Changelog](CHANGELOG.md)

## Install on macOS or Linux

Run `uname -sm`. Download the matching archive and [SHA256SUMS](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/SHA256SUMS) into the same directory. Each archive contains `bin/kramecs`, example charts, source code, tests and documentation.

| Platform | `uname -sm` | Download |
|---|---|---|
| macOS on Apple Silicon | `Darwin arm64` | [macOS ARM64 · ZIP](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-macos-arm64.zip) |
| macOS on Intel | `Darwin x86_64` | [macOS Intel · ZIP](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-macos-x86_64.zip) |
| Linux on ARM64 | `Linux aarch64` | [Linux ARM64 · tar.gz](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-linux-arm64.tar.gz) |
| Linux on Intel or AMD | `Linux x86_64` | [Linux x86_64 · tar.gz](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-linux-x86_64.tar.gz) |

**macOS** builds use ad hoc signatures and have no Apple notarization. Verify your download before extracting it.

```bash
archive="kramecs-1.0.1-macos-$(uname -m).zip"
awk -v file="$archive" '$2 == file' SHA256SUMS | shasum -a 256 -c - &&
  unzip "$archive"
```

**Linux** builds are statically linked with musl.

```bash
arch="$(uname -m)"
if [ "$arch" = aarch64 ]; then arch=arm64; fi
archive="kramecs-1.0.1-linux-$arch.tar.gz"
awk -v file="$archive" '$2 == file' SHA256SUMS | sha256sum -c - &&
  tar -xzf "$archive"
```

## Try a chart offline

Run these commands from the download directory. The CLI includes MiniJinja, YAML support and the AWS SDK. You can render the stack without AWS credentials, Helm, Kubernetes or the AWS CLI.

```bash
cd kramecs
./bin/kramecs --version
./bin/kramecs -C examples/store lint
./bin/kramecs -C examples/store template --manifest
./bin/kramecs -C examples/store deploy store --dry-run
```

The [store chart](examples/store) produces three services. Change [values.yaml](examples/store/values.yaml) for shared settings or [values-prod.yaml](examples/store/values-prod.yaml) for production overrides.

| Service | Development route | Capacity |
|---|---|---|
| API | `/api/*` | 1–4 tasks targeting 60% CPU |
| Web | `/*` | 1–3 tasks targeting 75% memory |
| Worker | No ALB route | One task |

The exact path `/api` matches the web rule. Use `/api/` or a path below it to reach the API. The [routing tests](docs/development.md#integration-tests) check the responding container before and after a route change and rollback.

## Run with Docker

Choose a [Docker image archive for Linux ARM64 or AMD64](docs/docker.md), or import the [combined OCI archive](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-oci-multiarch.tar.gz) on a multi-platform Docker engine. After [checking its SHA-256](docs/docker.md#verify-and-load), load the image locally.

```bash
docker load -i kramecs-1.0.1-oci-multiarch.tar.gz
docker run --rm --pull=never --network none kram-pro/kramecs:1.0.1 --version
```

## Start a project

```bash
./bin/kramecs create my-store --multi
./bin/kramecs -C my-store lint
./bin/kramecs -C my-store template --env prod
```

Choose a [deployment target](docs/guide.md#deployment-targets) before running commands that access a cluster.

| Task | Commands |
|---|---|
| Create and review | `create`, `lint`, `template`, `plan`, `diff` |
| Deploy and remove | `install`, `upgrade --atomic`, `deploy`, `uninstall --yes` |
| Check and recover | `test`, `status`, `history`, `get`, `resume`, `rollback` |
| Run a blue/green or canary rollout | `stage`, `traffic`, `promote`, `abort` |
| Distribute charts | `package`, `push`, `pull`, `dependency build` |

## Build from source

From the repository root, use stable Rust and your platform's build tools.

```bash
cargo build --locked --release
mkdir -p bin
cp target/release/kramecs bin/kramecs
bash tests/platform.sh
```

## Documentation

- [Charts, values, networking, scaling and release history](docs/guide.md)
- [Health checks, hooks, automatic recovery and progressive rollouts](docs/deployments.md)
- [OCI packages, Amazon ECR and chart dependencies](docs/charts.md)
- [Development, cross-compilation and local Floci tests](docs/development.md)
- [AWS sandbox checklist](docs/aws.md)
- [Platform and integration test results](docs/validation.md)
