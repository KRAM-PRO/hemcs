#!/usr/bin/env bash
# Run from the project root against an ephemeral local Floci instance.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z "${KRAMECS_BIN:-}" ]]; then
    cargo build --locked
    KRAMECS_BIN="${CARGO_TARGET_DIR:-target}/debug/kramecs"
fi
tool="$(cd "$(dirname "$KRAMECS_BIN")" && pwd)/$(basename "$KRAMECS_BIN")"
[[ -x "$tool" ]] || { echo "kramecs binary not found" >&2; exit 1; }
command -v aws >/dev/null
port="${FLOCI_TEST_PORT:-14577}"
[[ "$port" =~ ^[0-9]{4,5}$ ]] || exit 2
endpoint="http://127.0.0.1:$port"
tmp="$(mktemp -d)"
pid=""
cid=""
cleanup() {
    if [[ -n "$pid" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    fi
    if [[ -n "$cid" ]]; then docker stop "$cid" >/dev/null || true; fi
    if [[ -d "$tmp" && -f "$tmp/.kramecs-test" ]]; then rm -rf -- "$tmp"; fi
}
trap cleanup EXIT
touch "$tmp/.kramecs-test"
if curl -sS -o /dev/null --connect-timeout 1 "$endpoint" 2>/dev/null; then
    echo "Port $port is in use. Set FLOCI_TEST_PORT to a free port" >&2
    exit 2
fi
if [[ -n "${FLOCI_BIN:-}" ]]; then
    floci="$(cd "$(dirname "$FLOCI_BIN")" && pwd)/$(basename "$FLOCI_BIN")"
    (cd "$tmp" && exec env -i HOME="$tmp" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
        AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test AWS_DEFAULT_REGION=us-east-1 \
        QUARKUS_HTTP_PORT="$port" QUARKUS_HTTP_HOST=127.0.0.1 FLOCI_BASE_URL="$endpoint" \
        FLOCI_SERVICES_UI_ENABLED=false FLOCI_TELEMETRY_ENABLED=false \
        FLOCI_SERVICES_ECS_MOCK=true FLOCI_STORAGE_MODE=memory "$floci") > "$tmp/floci.log" 2>&1 &
    pid=$!
else
    cid="$(docker run --rm -d -p "127.0.0.1:$port:4566" \
        -e FLOCI_SERVICES_ECS_MOCK=true -e FLOCI_STORAGE_MODE=memory \
        -e FLOCI_SERVICES_UI_ENABLED=false floci/floci:2.7.0)"
fi
for i in {1..100}; do
    if curl --max-time 1 -fsS "$endpoint/_localstack/health" 2>/dev/null | grep -q 'UP'; then break; fi
    sleep 0.3
done
curl -fsS --max-time 3 "$endpoint/_localstack/health" >/dev/null || { echo "Could not start Floci" >&2; exit 1; }
# Both clients start with an empty environment and dummy credentials.
isolated() {
    env -i PATH="$PATH" HOME="$tmp" AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null \
        AWS_EC2_METADATA_DISABLED=true AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test AWS_PAGER="" \
        AWS_DEFAULT_REGION=us-east-1 AWS_ENDPOINT_URL="$endpoint" "$@"
}
local_aws() {
    isolated aws --endpoint-url "$endpoint" --region us-east-1 --output text "$@"
}
check() {
    if ! grep -Fq -- "$2" <<< "$1"; then
        printf 'Missing %s in\n%s\n' "$2" "$1" >&2
        exit 1
    fi
}
[[ "$(local_aws sts get-caller-identity --query Account)" == 000000000000 ]]
local_aws ecs create-cluster --cluster-name demo >/dev/null
local_aws s3api create-bucket --bucket kramecs-demo >/dev/null
local_aws s3api put-bucket-versioning --bucket kramecs-demo --versioning-configuration Status=Enabled
subnet="$(local_aws ec2 describe-subnets --query 'Subnets[0].SubnetId')"
vpc="$(local_aws ec2 describe-subnets --query 'Subnets[0].VpcId')"
group="$(local_aws ec2 describe-security-groups --filters "Name=vpc-id,Values=$vpc" --query 'SecurityGroups[0].GroupId')"
isolated "$tool" create "$tmp/orders"
sed -e "s/:4566/:$port/" -e "s/subnet-aaaaaaaa/$subnet/" -e "s/sg-bbbbbbbb/$group/" "$tmp/orders/kramecs.yaml" > "$tmp/floci.yaml"
kramecs_test() {
    isolated "$tool" -C "$tmp/orders" --config "$tmp/floci.yaml" --env dev --timeout 35 "$@"
}
check "$(kramecs_test lint)" 'valid: true'
check "$(kramecs_test plan orders)" 'applied: false'
check "$(kramecs_test install orders)" 'active: 1'
if kramecs_test install orders >/dev/null 2>&1; then echo "Duplicate installation succeeded"; exit 1; fi
key=kramecs/v1/000000000000/us-east-1/demo/dev/orders/history.yaml
etag="$(local_aws s3api head-object --bucket kramecs-demo --key "$key" --query ETag)"
check "$(kramecs_test status orders)" 'running: 1'
flags=(--set replicas=2 --set-string image.tag=1.28-alpine)
check "$(kramecs_test diff orders "${flags[@]}")" 'DesiredCount'
check "$(kramecs_test upgrade orders "${flags[@]}")" 'active: 2'
check "$(kramecs_test status orders)" 'running: 2'
check "$(kramecs_test deploy orders "${flags[@]}")" 'changes: []'
check "$(kramecs_test get orders)" 'nginx:1.28-alpine'
# Simulate a writer that read revision 1. S3 must reject its stale ETag.
local_aws s3api get-object --bucket kramecs-demo --key "$key" "$tmp/snapshot.yaml" >/dev/null
if local_aws s3api put-object --bucket kramecs-demo --key "$key" --body "$tmp/snapshot.yaml" \
    --if-match "$etag" >"$tmp/conflict.log" 2>&1; then
    echo "S3 accepted a write with a stale ETag" >&2
    exit 1
fi
grep -Eq 'PreconditionFailed|412' "$tmp/conflict.log" || { cat "$tmp/conflict.log"; exit 1; }
if kramecs_test rollback orders 99 >/dev/null 2>&1; then echo "Invalid rollback succeeded"; exit 1; fi
check "$(kramecs_test rollback orders 1 --dry-run)" 'nginx:1.27-alpine'
check "$(kramecs_test rollback orders 1)" 'active: 3'
status="$(kramecs_test status orders)"
check "$status" 'running: 1'
task="$(local_aws ecs list-services --cluster demo --query 'serviceArns[0]')"
arn="$(local_aws ecs describe-services --cluster demo --services "$task" --query 'services[0].taskDefinition')"
check "$(local_aws ecs describe-task-definition --task-definition "$arn" --query 'taskDefinition.containerDefinitions[0].image')" 'nginx:1.27-alpine'
check "$(kramecs_test history orders)" 'from: 1'
[[ -n "$etag" && "$etag" != "$(local_aws s3api head-object --bucket kramecs-demo --key "$key" --query ETag)" ]]
if kramecs_test uninstall orders >/dev/null 2>&1; then echo "Uninstall skipped confirmation"; exit 1; fi
check "$(kramecs_test uninstall orders --yes)" 'active: null'
check "$(kramecs_test status orders)" 'cloudFormation: null'
check "$(kramecs_test history orders)" 'revision: 4'
[[ "$(local_aws ecs list-tasks --cluster demo --desired-status RUNNING --query 'length(taskArns)')" == 0 ]]
echo 'OK · Floci · install, upgrade, idempotency, rollback, history and uninstall'

# Three services, two routes, one ALB and two independent policies.
test_vpc="$(local_aws ec2 create-vpc --cidr-block 10.77.0.0/16 --query Vpc.VpcId)"
net1="$(local_aws ec2 create-subnet --vpc-id "$test_vpc" --availability-zone us-east-1a --cidr-block 10.77.1.0/24 --query Subnet.SubnetId)"
net2="$(local_aws ec2 create-subnet --vpc-id "$test_vpc" --availability-zone us-east-1b --cidr-block 10.77.2.0/24 --query Subnet.SubnetId)"
alb_sg="$(local_aws ec2 create-security-group --group-name demo-alb --description ALB --vpc-id "$test_vpc" --query GroupId)"
task_sg="$(local_aws ec2 create-security-group --group-name demo-task --description ECS --vpc-id "$test_vpc" --query GroupId)"
local_aws ec2 authorize-security-group-ingress --group-id "$task_sg" --protocol tcp --port 80 --source-group "$alb_sg" >/dev/null
isolated "$tool" create "$tmp/store" --multi
sed -e "s/:4566/:$port/" -e "s/vpc-aaaaaaaa/$test_vpc/" -e "s/subnet-aaaaaaaa/$net1/" \
    -e "s/subnet-bbbbbbbb/$net2/" -e "s/sg-aaaaaaaa/$alb_sg/" -e "s/sg-bbbbbbbb/$task_sg/" \
    "$tmp/store/kramecs.yaml" > "$tmp/multi.yaml"
multi() {
    isolated "$tool" -C "$tmp/store" --config "$tmp/multi.yaml" --env dev --timeout 40 "$@"
}
equals() {
    if [[ "$1" != "$2" ]]; then printf 'Got <%s>, expected <%s>\n' "$1" "$2" >&2; exit 1; fi
}
check "$(multi lint)" 'valid: true'
check "$(multi install store)" 'active: 1'
status="$(multi status store)"
echo "$status"
for component in api web worker; do check "$status" "  $component:"; done
stack="$(multi template | awk '/^  ServiceNameApi:/ {getline; print $2}' | sed 's/-api$//')"
[[ "$stack" == kramecs-dev-store-* ]]
api="$stack-api"
web="$stack-web"
worker="$stack-worker"
ecs_field(){
    local_aws ecs describe-services --cluster demo --services "$1" --query "services[0].$2"
}
equals "$(local_aws ecs list-services --cluster demo --query 'length(serviceArns)')" 3
equals "$(local_aws ecs describe-services --cluster demo --services "$worker" --query 'length(services[0].loadBalancers || `[]`)')" 0
equals "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" 1
lb="$(local_aws elbv2 describe-load-balancers --query 'LoadBalancers[0].LoadBalancerArn')"
listener="$(local_aws elbv2 describe-listeners --load-balancer-arn "$lb" --query 'Listeners[0].ListenerArn')"
equals "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" 2
rule_field(){
    local_aws elbv2 describe-rules --listener-arn "$listener" --query "Rules[?Priority=='$1'].$2 | [0]"
}
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/api/*'
equals "$(rule_field 100 'Conditions[0].Values[0]')" '/*'
for pair in "$api:10" "$web:100"; do
    svc="${pair%:*}"; priority="${pair#*:}"
    target="$(rule_field "$priority" 'Actions[0].TargetGroupArn')"
    [[ "$target" == arn:*:targetgroup/* ]]
    equals "$(ecs_field "$svc" 'loadBalancers[0].targetGroupArn')" "$target"
    equals "$(local_aws elbv2 describe-target-groups --target-group-arns "$target" --query 'TargetGroups[0].TargetType')" ip
done
scalable(){
    local_aws application-autoscaling describe-scalable-targets --service-namespace ecs --query "$1"
}
policies(){
    local_aws application-autoscaling describe-scaling-policies --service-namespace ecs --query "$1"
}
equals "$(scalable 'length(ScalableTargets)')" 2
equals "$(policies 'length(ScalingPolicies)')" 2
check "$(policies 'ScalingPolicies[].TargetTrackingScalingPolicyConfiguration.PredefinedMetricSpecification.PredefinedMetricType')" 'ECSServiceAverageCPUUtilization'
check "$(policies 'ScalingPolicies[].TargetTrackingScalingPolicyConfiguration.PredefinedMetricSpecification.PredefinedMetricType')" 'ECSServiceAverageMemoryUtilization'
echo 'OK · three services · linked rules and target groups · CPU and memory policies'
change=(--set services.worker.replicas=2 --set services.api.autoscaling.max=6 --set-string 'services.api.ingress.path=/v2/*')
check "$(multi diff store "${change[@]}")" 'MaxCapacity'
check "$(multi upgrade store "${change[@]}")" 'active: 2'
equals "$(ecs_field "$worker" runningCount)" 2
equals "$(scalable "ScalableTargets[?ResourceId=='service/demo/$api'].MaxCapacity | [0]")" 6
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/v2/*'
check "$(multi deploy store "${change[@]}")" 'changes: []'
check "$(multi rollback store 1)" 'active: 3'
equals "$(ecs_field "$worker" runningCount)" 1
equals "$(scalable "ScalableTargets[?ResourceId=='service/demo/$api'].MaxCapacity | [0]")" 4
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/api/*'
check "$(multi history store)" 'from: 1'
echo 'OK · upgraded and restored the route, scaling limits and replica count together'

# A second release adds its own rule on the store listener.
sed '/^    alb:$/,$d' "$tmp/multi.yaml" > "$tmp/shared.yaml"
printf '    alb:\n      vpcId: %s\n      listenerArn: "%s"\n' "$test_vpc" "$listener" >> "$tmp/shared.yaml"
shared() {
    isolated "$tool" -C "$tmp/store" --config "$tmp/shared.yaml" --env dev --timeout 40 "$@"
}
opts=(--set services.web=null --set services.api.autoscaling=null --set services.api.ingress.priority=5 --set-string 'services.api.ingress.path=/preview/*')
check "$(shared install preview "${opts[@]}" --set services.worker=null)" 'active: 1'
equals "$(rule_field 5 'Conditions[0].Values[0]')" '/preview/*'
equals "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" 1
equals "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" 3
check "$(shared upgrade preview "${opts[@]}")" 'active: 2'
check "$(shared status preview)" '  worker:'
equals "$(local_aws ecs list-services --cluster demo --query 'length(serviceArns)')" 5
check "$(shared uninstall preview --yes)" 'active: null'
equals "$(local_aws elbv2 describe-listeners --load-balancer-arn "$lb" --query 'Listeners[0].ListenerArn')" "$listener"
equals "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" 2
equals "$(local_aws elbv2 describe-rules --listener-arn "$listener" --query "length(Rules[?Priority=='5'])")" 0
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/api/*'
echo 'OK · shared listener · added a service and removed the second release in isolation'

# Inject several CloudWatch metric windows and observe ECS.
scale_out() {
    local svc="$1" metric="$2" max="$3" now offset seconds timestamp count i
    local metrics=()
    now="$(date +%s)"
    for offset in 330 270 210 150 90 30 0; do
        seconds=$((now-offset))
        timestamp="$(date -u -r "$seconds" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -d "@$seconds" +%Y-%m-%dT%H:%M:%SZ)"
        metrics+=("MetricName=$metric,Dimensions=[{Name=ClusterName,Value=demo},{Name=ServiceName,Value=$svc}],Value=95,Unit=Percent,Timestamp=$timestamp")
    done
    local_aws cloudwatch put-metric-data --namespace AWS/ECS --metric-data "${metrics[@]}" >/dev/null || return 1
    for i in {1..35}; do
        count="$(ecs_field "$svc" desiredCount)"
        if [[ "$count" -gt 1 && "$count" -le "$max" && "$(ecs_field "$svc" runningCount)" == "$count" ]]; then
            echo "$count"
            return 0
        fi
        sleep 2
    done
    local_aws cloudwatch describe-alarms --query 'MetricAlarms[].[MetricName,StateValue,StateReason]' >&2
    return 1
}
count="$(scale_out "$api" CPUUtilization 4)"
equals "$(ecs_field "$web" desiredCount)" 1
equals "$(ecs_field "$worker" desiredCount)" 1
echo "OK · simulated CPU at 95% · API scaled from 1 to $count tasks, web and worker stayed at 1"
web_count="$(scale_out "$web" MemoryUtilization 3)"
equals "$(ecs_field "$worker" desiredCount)" 1
echo "OK · simulated memory at 95% · web scaled from 1 to $web_count tasks, worker stayed at 1"
check "$(multi upgrade store --set services.worker.replicas=2)" 'active: 4'
[[ "$(ecs_field "$api" desiredCount)" -ge "$count" ]]
[[ "$(ecs_field "$web" desiredCount)" -ge "$web_count" ]]
check "$(multi uninstall store --yes)" 'active: null'
equals "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" 0
equals "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" 0
equals "$(scalable 'length(ScalableTargets)')" 0
equals "$(policies 'length(ScalingPolicies)')" 0
equals "$(local_aws ecs list-tasks --cluster demo --desired-status RUNNING --query 'length(taskArns)')" 0
echo 'OK · removed the ALB, target groups, policies and tasks'
