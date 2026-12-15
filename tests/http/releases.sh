# Sourced by floci-http.sh, using its isolated credentials and temporary stack.
[[ "$scheme" == http ]] || die 'La batería de tráfico extendida requiere HTTP'
must_fail() {
    if k "$@" > "$tmp/failure" 2>&1; then cat "$tmp/failure"; die "Debía fallar: $1"; fi
}
must_match() {
    grep -Fq "$1" "$tmp/failure" || { cat "$tmp/failure"; die "Falta $1"; }
}

k test tienda > "$tmp/test"
grep -q 'passed: true' "$tmp/test"
# A local precondition stops the operation before reserving a new revision.
must_fail upgrade tienda "${values[@]}" --set 'services.api.hooks.preUpgrade=[{path: /api/error}]'
must_match 'preUpgrade'
k status tienda | grep 'active: 3'
echo "OK · preUpgrade impidió aplicar la revisión"

# Exercise health independently of the GET checks without replacing the service.
tg="$(cat "$tmp/api.tg")"
local_aws elbv2 modify-target-group --target-group-arn "$tg" --health-check-path /error >/dev/null
for i in {1..20}; do
    if [[ "$(local_aws elbv2 describe-target-health --target-group-arn "$tg" --query 'TargetHealthDescriptions[0].TargetHealth.State')" == unhealthy ]]; then break; fi
    sleep 1
done
must_fail test tienda --timeout 0
must_match unhealthy
local_aws elbv2 modify-target-group --target-group-arn "$tg" --health-check-path / >/dev/null
healthy api
echo 'OK · detectado un destino no saludable'
must_fail upgrade tienda "${values[@]}" --atomic --set-string services.api.environment.PROBE_VERSION=faulty --set 'services.api.checks=[{path: /api/error}]'
must_match 'status: 503'
must_match 'recovered: true'
k status tienda | grep 'active: 5'
echo "OK · 503 de API, recuperación desde la revisión 3"

must_fail upgrade tienda "${values[@]}" --atomic --set 'services.api.checks=[{path: /web, contains: "api"}]'
must_match 'contentMatched: false'
must_match 'recovered: true'
k history tienda > "$tmp/history"
grep -q 'recoveryFor: 6' "$tmp/history"
grep -q 'active: 7' "$tmp/history"
echo "OK · 200 del servicio equivocado, recuperación desde la revisión 5"

get_version() {
    curl -q --noproxy '*' -fsS --max-time 5 -H "Host: $dns" "$@" "$listener/api/version" | jq -er .version
}
new=(--set-string services.api.environment.PROBE_VERSION=green)
k stage tienda "${values[@]}" "${new[@]}" --service api --strategy blue-green
[[ "$(get_version)" == blue && "$(get_version -H 'X-Kramecs-Preview: candidate')" == green ]]
k abort tienda
[[ "$(get_version -H 'X-Kramecs-Preview: candidate')" == blue ]]
echo "OK · Blue/Green aislado y cancelado"
k stage tienda "${values[@]}" "${new[@]}" --service api --strategy canary
k traffic tienda 40
for _ in {1..80}; do get_version; done > "$tmp/split"
green="$(grep -c '^green$' "$tmp/split")"
blue="$(grep -c '^blue$' "$tmp/split")"
[[ "$green" -gt 0 && "$blue" -gt 0 && "$((green+blue))" == 80 ]]
echo "OK · Canary al 40 % · $green peticiones a la candidata y $blue a la estable"
k promote tienda
k test tienda
[[ "$(get_version)" == green && "$(get_version -H 'X-Kramecs-Preview: stable')" == green ]]
k upgrade tienda "${values[@]}" "${new[@]}" | grep 'changes: \[\]'
echo 'OK · promoción sin volver a crear la revisión al repetir upgrade'
k rollback tienda 7
k test tienda
[[ "$(get_version)" == blue ]]
echo 'OK · restauración de la versión original después de la promoción'
k stage tienda "${values[@]}" "${new[@]}" --service api --strategy blue-green
k promote tienda
[[ "$(get_version)" == green ]]
echo 'OK · promoción directa Blue/Green'
# Stop after CloudFormation accepted the change by disconnecting just the GET tests.
address=127.0.0.1:1 must_fail upgrade tienda "${values[@]}" "${new[@]}" --atomic --set services.worker.replicas=2
must_match 'Comprobación incierta'
k status tienda | grep 'pending: 16'
k resume tienda
k status tienda | grep 'active: 16'
echo "OK · fallo de transporte y resume sin reenviar la actualización"
must_fail upgrade tienda "${values[@]}" "${new[@]}" --atomic --set 'services.api.hooks.postUpgrade=[{path: /api/error}]'
must_match 'postUpgrade'
must_match 'recovered: true'
k status tienda | grep 'active: 18'
k test tienda
[[ "$(get_version)" == green ]]
echo "OK · fallo de postUpgrade y rollback verificado con la versión promovida"
