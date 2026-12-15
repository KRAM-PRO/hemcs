#!/usr/bin/env bash
# Offline only. No account discovery or remote operations.
set -euo pipefail
cd "$(dirname "$0")/.."
tool="${KRAMECS_BIN:-$PWD/bin/kramecs}"
cfg="${1:-examples/aws-sandbox/kramecs.example.yaml}"
values="${2:-examples/aws-sandbox/values.example.yaml}"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
k() { "$tool" -C examples/tienda --config "$cfg" --env sandbox "$@" -f "$values"; }
k lint
k template tienda-sandbox > "$tmp/stack.yaml"
k upgrade tienda-sandbox --atomic --dry-run > "$tmp/upgrade.yaml"
diff "$tmp/stack.yaml" "$tmp/upgrade.yaml"
[[ "$(grep -c 'Type: AWS::ECS::Service$' "$tmp/stack.yaml")" == 3 ]]
grep -q 'Protocol: HTTPS' "$tmp/stack.yaml"
grep -q 'Type: AWS::ApplicationAutoScaling::ScalingPolicy' "$tmp/stack.yaml"
if command -v cfn-lint >/dev/null; then
    cfn-lint -r eu-west-1 -t "$tmp/stack.yaml"
    echo 'OK · cfn-lint'
fi
echo 'OK · validación local de la plantilla de sandbox · sin llamadas a AWS'
