#!/usr/bin/env bash
# Build the release images from two statically linked Linux binaries.
set -euo pipefail
if [[ $# != 3 ]]; then
    echo "Usage: $0 /path/to/arm64/kramecs /path/to/amd64/kramecs output-directory" >&2
    exit 2
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(awk -F '"' '/^version = "/ {print $2; exit}' "$root/Cargo.toml")"
out="$3"
mkdir -p "$out"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/arm64" "$tmp/amd64"
cp "$1" "$tmp/arm64/kramecs"
cp "$2" "$tmp/amd64/kramecs"
cp "$root/docker/Dockerfile" "$tmp/Dockerfile"
for arch in arm64 amd64 multiarch; do
    tag="$version-$arch"
    platform="linux/$arch"
    type=docker
    if [[ "$arch" == multiarch ]]; then
        tag="$version"
        platform=linux/arm64,linux/amd64
        type=oci
    fi
    name="kramecs-$version-$type-$arch.tar.gz"
    if [[ -e "$out/$name" ]]; then echo "File exists: $out/$name" >&2; exit 1; fi
    docker buildx build --platform "$platform" --pull=false --network none \
        --build-arg "VERSION=$version" --provenance=false --sbom=false \
        --tag "kram-pro/kramecs:$tag" --output "type=$type,dest=$tmp/$arch.tar" "$tmp"
    gzip -n -c "$tmp/$arch.tar" > "$out/$name"
done
