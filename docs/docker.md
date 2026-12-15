# Run kramecs in Docker

These images run the kramecs CLI. To deploy application containers, set the service images in your chart. The CLI image contains the Linux binary and a CA certificate bundle. It runs as UID and GID 65532, with `/work` as its working directory and `kramecs` as its entry point.

## Pick an archive

Download one file and [SHA256SUMS](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/SHA256SUMS) from the same release. The image archives work offline after import.

| Archive | Image loaded locally |
|---|---|
| [Docker ARM64](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-docker-arm64.tar.gz) | `kram-pro/kramecs:1.0.1-arm64` |
| [Docker AMD64](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-docker-amd64.tar.gz) | `kram-pro/kramecs:1.0.1-amd64` |
| [OCI multi-platform archive](https://github.com/KRAM-PRO/hemcs/releases/download/v1.0.1/kramecs-1.0.1-oci-multiarch.tar.gz) | `kram-pro/kramecs:1.0.1` for both Linux architectures |

Use the single-platform archive on an engine with a classic image store. The combined archive was tested on Docker Desktop with a multi-platform image store. The names above are local tags. Use `--pull=never` to keep the CLI on the imported image.

## Verify and load

Run this in the download directory. Choose `arm64` or `amd64` to match the Docker engine.

```bash
arch=arm64
archive="kramecs-1.0.1-docker-$arch.tar.gz"
image="kram-pro/kramecs:1.0.1-$arch"
awk -v file="$archive" '$2 == file' SHA256SUMS | shasum -a 256 -c - &&
  docker load -i "$archive" &&
  docker run --rm --pull=never --network none "$image" --version
```

For the combined archive, set `archive=kramecs-1.0.1-oci-multiarch.tar.gz` and `image=kram-pro/kramecs:1.0.1` before running the verification and import. On Linux you can substitute `sha256sum -c -` for `shasum -a 256 -c -`.

## Render a local chart

With `image` set in your shell, switch to the project root. Mount the chart read-only. The sample below disables networking and drops Linux capabilities.

```bash
docker run --rm --pull=never --network none --read-only --cap-drop=ALL \
  --tmpfs /tmp:rw,noexec \
  --mount "type=bind,src=$PWD/examples/store,dst=/work,readonly" \
  "$image" deploy store --dry-run
```

Replace the final arguments with `lint` or `template --manifest` to inspect the chart. The container user needs read access to the mounted files. For `create`, `pull` or `package`, give the process a writable output mount and use `--user "$(id -u):$(id -g)"` if appropriate.

For local integration, loopback points to the container itself. To reach a Floci container on its own loopback port, use `--network container:<floci-container>` in place of `--network none`. Prepare the cluster, bucket and network IDs first. The [integration tests](development.md#integration-tests) manage these fixtures automatically. Only the Floci test service needs access to a Docker socket.

## Build the archives

Build both static Linux executables using the [cross-compilation instructions](development.md#cross-compilation). Run [docker/package.sh](../docker/package.sh) with Docker Buildx and an empty output directory.

```bash
bash docker/package.sh \
  target/aarch64-unknown-linux-musl/release/kramecs \
  target/x86_64-unknown-linux-musl/release/kramecs \
  dist/images
```

The [Dockerfile](../docker/Dockerfile) copies certificates from the build platform's `python:3.12-slim` image and uses `scratch` for the final image. The build context contains only the Dockerfile and binaries. The script exports files locally and leaves publishing to the release process.
