# OCI charts and dependencies

## Package offline

```bash
./bin/kramecs -C examples/store package -d dist
```

The result is `dist/store-0.2.0.tgz`. `Chart.yaml` controls chart versioning independently of the CLI version. The YAML output includes `layerDigest` for the archive and `digest` for the full OCI manifest. Pin the **manifest digest** for dependencies. The command refuses to overwrite an existing archive.

Packages include chart metadata, defaults, environment values, YAML templates and declared subcharts. Target configuration (`kramecs.yaml`), local overrides (`*.local.yaml`), `.env` and binaries stay outside the package. Review values for cleartext secrets before publishing. Limits are 512 regular files, 8 MiB of content and eight dependency levels.

## Publish and pull

Use an existing ECR repository in the target account and region. Its final path segment must match the chart name. Configure immutable tags on ECR to protect against concurrent replacements.

The example uses the local `dev` target, a running Floci instance with a Docker registry and a pre-created `charts/store` repository. For a complete ephemeral environment, run `bash tests/floci-registry.sh` as described in [development](development.md).

```bash
repo=oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/charts/store
./bin/kramecs -C examples/store push "$repo"
./bin/kramecs -C examples/store pull "$repo" --version 0.2.0 -d checkout
./bin/kramecs -C checkout/store --config examples/store/kramecs.yaml lint
```

`push` builds the package from the directory, uploads layers through the ECR API and registers the manifest. Repeating the same tag and digest returns `pushed: false`. A different digest at an occupied version fails. SemVer build metadata uses an underscore in the tag.

`pull` checks manifest identity, size, layer SHA-256, file paths and chart identity before writing a new destination directory. Pin a manifest with `--digest sha256:…`. Supply local targets using `--config` after pulling.

The format uses `application/vnd.kramecs.chart.config.v1+json` and a single `application/vnd.kramecs.chart.content.v1.tar+gzip` layer. These artifacts use the kramecs template engine. The client supports private ECR in the commercial AWS partition and local ECR emulation through Floci. For the CLI container image itself, see [Docker](docker.md).

## Compose charts

For a local dependency, place the chart in `charts/store` and declare it in the parent `Chart.yaml`.

```yaml
dependencies:
  - name: store
    version: 0.2.0
```

To fetch it from ECR, include the repository and the complete manifest digest from `push`. Replace the placeholder before running the build.

```yaml
dependencies:
  - name: store
    version: 0.2.0
    repository: oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/charts/store
    digest: "sha256:<64 hexadecimal digits>"
```

Run `kramecs dependency build` in the parent chart. It downloads missing direct dependencies and verifies those on disk. A child package includes its transitive dependencies. When changing a dependency, save the previous version and move it out of the destination directory first. `lint` and `template` read already installed dependencies.

The parent can override child values in its own `values.yaml`.

```yaml
dependencies:
  store:
    services:
      worker:
        replicas: 3
```

The child merges defaults, environment values and parent overrides. All services share the target, release, listener and rollback lifecycle. Choose unique service names and rule priorities across the tree. Two subcharts that both use only `{{ release }}` as their service name will collide.
