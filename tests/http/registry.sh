uri=oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/charts/tienda
local_aws ecr create-repository --repository-name charts/tienda --image-tag-mutability IMMUTABLE >/dev/null
k package -d "$tmp/dist" > "$tmp/pkg"
cat "$tmp/pkg"
k push "$uri" > "$tmp/push"
cat "$tmp/push"
hash="$(awk '/^digest:/ {print $2}' "$tmp/pkg")"
[[ "$hash" == sha256:* ]]
grep -Fq "$hash" "$tmp/push"
k push "$uri" | grep 'pushed: false'
actual="$(local_aws ecr describe-images --repository-name charts/tienda --query 'imageDetails[0].imageDigest')"
[[ "$actual" == "$hash" ]]
if k pull "$uri" --version 0.2.0 --digest "sha256:$(printf '0%.0s' {1..64})" -d "$tmp/bad" >"$tmp/refused" 2>&1; then exit 1; fi
grep -q 'Digest OCI' "$tmp/refused"
[[ ! -e "$tmp/bad/tienda" ]]
k pull "$uri" --version 0.2.0 --digest "$hash" -d "$tmp/checkout"
[[ ! -e "$tmp/checkout/tienda/kramecs.yaml" ]]
other() { isolated "$tool" -C "$1" --config "$tmp/kramecs.yaml" "${@:2}"; }
k template --manifest > "$tmp/original"
other "$tmp/checkout/tienda" template --manifest > "$tmp/from-ecr"
diff "$tmp/original" "$tmp/from-ecr"
echo "OK · publicación OCI, digest ECR, repetición y descarga sin configuración local"
isolated "$tool" create "$tmp/parent"
cat >> "$tmp/parent/Chart.yaml" <<YAML
dependencies:
  - name: tienda
    version: 0.2.0
    repository: $uri
    digest: "$hash"
YAML
other "$tmp/parent" dependency build
other "$tmp/parent" lint --set dependencies.tienda.services.worker.replicas=3
other "$tmp/parent" template --manifest --set dependencies.tienda.services.worker.replicas=3 > "$tmp/combined"
[[ "$(grep -c '^kind: Service' "$tmp/combined")" == 4 ]]
grep 'replicas: 3' "$tmp/combined"
echo '# cambio local' >> "$tmp/parent/charts/tienda/values.yaml"
if other "$tmp/parent" lint >"$tmp/check" 2>&1; then exit 1; fi
grep -q 'Digest inválido' "$tmp/check"
echo "OK · dependency build desde ECR, 4 servicios, override y detección de alteración"
local_aws ecr delete-repository --repository-name charts/tienda --force >/dev/null
