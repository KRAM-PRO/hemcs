#!/usr/bin/env bash
# Exercise a prebuilt executable offline.
set -euo pipefail
cd "$(dirname "$0")/.."
tool="${KRAMECS_BIN:-$PWD/bin/kramecs}"
[[ -x "$tool" ]] || { echo "Set KRAMECS_BIN to the executable path." >&2; exit 1; }
version="$(awk -F '"' '/^version = "/ {print $2; exit}' Cargo.toml)"
[[ "$("$tool" --version)" == "kramecs $version" ]]
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/first" "$tmp/second"
"$tool" create "$tmp/sample" --multi >/dev/null
"$tool" -C "$tmp/sample" lint
store() { "$tool" -C examples/store "$@"; }
store lint --env prod
store template --manifest > "$tmp/manifest.yaml"
[[ "$(grep -c '^kind: Service$' "$tmp/manifest.yaml")" == 3 ]]
store template store > "$tmp/stack.yaml"
store deploy store --dry-run > "$tmp/dry-run.yaml"
cmp "$tmp/stack.yaml" "$tmp/dry-run.yaml"
[[ "$(grep -c 'Type: AWS::ECS::Service$' "$tmp/stack.yaml")" == 3 ]]
[[ "$(grep -c 'Type: AWS::ApplicationAutoScaling::ScalingPolicy$' "$tmp/stack.yaml")" == 2 ]]
grep -q 'Type: AWS::ElasticLoadBalancingV2::LoadBalancer$' "$tmp/stack.yaml"
store package -d "$tmp/first" >/dev/null
store package -d "$tmp/second" >/dev/null
cmp "$tmp/first/"*.tgz "$tmp/second/"*.tgz
(
    cd "$tmp"
    if command -v sha256sum >/dev/null; then
        sha256sum manifest.yaml stack.yaml first/*.tgz
    else
        shasum -a 256 manifest.yaml stack.yaml first/*.tgz
    fi
)
echo "OK · kramecs $version · creation, validation, rendering, dry run and reproducible package"
