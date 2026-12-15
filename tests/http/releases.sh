# Sourced by floci-http.sh, using its isolated credentials and temporary stack.
[[ "$scheme" == http ]] || die 'Extended traffic tests require HTTP'
must_fail() {
    if k "$@" > "$tmp/failure" 2>&1; then cat "$tmp/failure"; die "Expected $1 to fail"; fi
}
must_match() {
    grep -Fq "$1" "$tmp/failure" || { cat "$tmp/failure"; die "Missing $1"; }
}

k test store > "$tmp/test"
grep -q 'passed: true' "$tmp/test"
# A local precondition stops the operation before reserving a new revision.
must_fail upgrade store "${values[@]}" --set 'services.api.hooks.preUpgrade=[{path: /api/error}]'
must_match 'preUpgrade'
k status store | grep 'active: 3'
echo "OK · preUpgrade prevented the update"

# Exercise health independently of the GET checks without replacing the service.
tg="$(cat "$tmp/api.tg")"
local_aws elbv2 modify-target-group --target-group-arn "$tg" --health-check-path /error >/dev/null
for i in {1..20}; do
    if [[ "$(local_aws elbv2 describe-target-health --target-group-arn "$tg" --query 'TargetHealthDescriptions[0].TargetHealth.State')" == unhealthy ]]; then break; fi
    sleep 1
done
must_fail test store --timeout 0
must_match unhealthy
local_aws elbv2 modify-target-group --target-group-arn "$tg" --health-check-path / >/dev/null
healthy api
echo 'OK · detected an unhealthy target'
must_fail upgrade store "${values[@]}" --atomic --set-string services.api.environment.PROBE_VERSION=faulty --set 'services.api.checks=[{path: /api/error}]'
must_match 'status: 503'
must_match 'recovered: true'
k status store | grep 'active: 5'
echo "OK · API returned 503, recovered from revision 3"

must_fail upgrade store "${values[@]}" --atomic --set 'services.api.checks=[{path: /web, contains: "api"}]'
must_match 'contentMatched: false'
must_match 'recovered: true'
k history store > "$tmp/history"
grep -q 'recoveryFor: 6' "$tmp/history"
grep -q 'active: 7' "$tmp/history"
echo "OK · wrong service returned 200, recovered from revision 5"

get_version() {
    curl -q --noproxy '*' -fsS --max-time 5 -H "Host: $dns" "$@" "$listener/api/version" | jq -er .version
}
new=(--set-string services.api.environment.PROBE_VERSION=green)
k stage store "${values[@]}" "${new[@]}" --service api --strategy blue-green
[[ "$(get_version)" == blue && "$(get_version -H 'X-Kramecs-Preview: candidate')" == green ]]
k abort store
[[ "$(get_version -H 'X-Kramecs-Preview: candidate')" == blue ]]
echo "OK · isolated and aborted a blue/green deployment"
k stage store "${values[@]}" "${new[@]}" --service api --strategy canary
k traffic store 40
for _ in {1..80}; do get_version; done > "$tmp/split"
green="$(grep -c '^green$' "$tmp/split")"
blue="$(grep -c '^blue$' "$tmp/split")"
[[ "$green" -gt 0 && "$blue" -gt 0 && "$((green+blue))" == 80 ]]
echo "OK · 40% canary · $green requests to the candidate and $blue to the stable service"
k promote store
k test store
[[ "$(get_version)" == green && "$(get_version -H 'X-Kramecs-Preview: stable')" == green ]]
k upgrade store "${values[@]}" "${new[@]}" | grep 'changes: \[\]'
echo 'OK · repeating upgrade after promotion did not create another revision'
k rollback store 7
k test store
[[ "$(get_version)" == blue ]]
echo 'OK · restored the original version after promotion'
k stage store "${values[@]}" "${new[@]}" --service api --strategy blue-green
k promote store
[[ "$(get_version)" == green ]]
echo 'OK · direct blue/green promotion'
# Stop after CloudFormation accepted the change by disconnecting just the GET tests.
address=127.0.0.1:1 must_fail upgrade store "${values[@]}" "${new[@]}" --atomic --set services.worker.replicas=2
must_match 'Check was inconclusive'
k status store | grep 'pending: 16'
k resume store
k status store | grep 'active: 16'
echo "OK · resumed after a transport failure without resubmitting the update"
must_fail upgrade store "${values[@]}" "${new[@]}" --atomic --set 'services.api.hooks.postUpgrade=[{path: /api/error}]'
must_match 'postUpgrade'
must_match 'recovered: true'
k status store | grep 'active: 18'
k test store
[[ "$(get_version)" == green ]]
echo "OK · postUpgrade failed and rollback to the promoted version passed verification"
