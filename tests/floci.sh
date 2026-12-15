#!/usr/bin/env bash
# Ejecutar desde la raíz del proyecto. Solo se permiten pruebas en un Floci efímero local.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z "${KRAMECS_BIN:-}" ]]; then
    cargo build --locked
    KRAMECS_BIN="${CARGO_TARGET_DIR:-target}/debug/kramecs"
fi
tool="$(cd "$(dirname "$KRAMECS_BIN")" && pwd)/$(basename "$KRAMECS_BIN")"
[[ -x "$tool" ]] || { echo "No se encuentra el binario kramecs" >&2; exit 1; }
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
    echo "Puerto $port ocupado. Selecciona otro con FLOCI_TEST_PORT" >&2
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
curl -fsS --max-time 3 "$endpoint/_localstack/health" >/dev/null || { echo "No se pudo iniciar Floci" >&2; exit 1; }
# Ambos clientes usan un entorno vacío y credenciales ficticias.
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
        printf 'Falta %s en\n%s\n' "$2" "$1" >&2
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
isolated "$tool" create "$tmp/pedidos"
sed -e "s/:4566/:$port/" -e "s/subnet-aaaaaaaa/$subnet/" -e "s/sg-bbbbbbbb/$group/" "$tmp/pedidos/kramecs.yaml" > "$tmp/floci.yaml"
kramecs_test() {
    isolated "$tool" -C "$tmp/pedidos" --config "$tmp/floci.yaml" --env dev --timeout 35 "$@"
}
check "$(kramecs_test lint)" 'valid: true'
check "$(kramecs_test plan pedidos)" 'applied: false'
check "$(kramecs_test install pedidos)" 'active: 1'
if kramecs_test install pedidos >/dev/null 2>&1; then echo "Doble instalación aceptada"; exit 1; fi
key=kramecs/v1/000000000000/us-east-1/demo/dev/pedidos/history.yaml
etag="$(local_aws s3api head-object --bucket kramecs-demo --key "$key" --query ETag)"
check "$(kramecs_test status pedidos)" 'running: 1'
flags=(--set replicas=2 --set-string image.tag=1.28-alpine)
check "$(kramecs_test diff pedidos "${flags[@]}")" 'DesiredCount'
check "$(kramecs_test upgrade pedidos "${flags[@]}")" 'active: 2'
check "$(kramecs_test status pedidos)" 'running: 2'
check "$(kramecs_test deploy pedidos "${flags[@]}")" 'changes: []'
check "$(kramecs_test get pedidos)" 'nginx:1.28-alpine'
# Simula un escritor que leyó la revisión 1. S3 debe rechazar su ETag obsoleto.
local_aws s3api get-object --bucket kramecs-demo --key "$key" "$tmp/snapshot.yaml" >/dev/null
if local_aws s3api put-object --bucket kramecs-demo --key "$key" --body "$tmp/snapshot.yaml" \
    --if-match "$etag" >"$tmp/conflict.log" 2>&1; then
    echo "S3 aceptó una escritura con el ETag anterior" >&2
    exit 1
fi
grep -Eq 'PreconditionFailed|412' "$tmp/conflict.log" || { cat "$tmp/conflict.log"; exit 1; }
if kramecs_test rollback pedidos 99 >/dev/null 2>&1; then echo "Rollback no válido"; exit 1; fi
check "$(kramecs_test rollback pedidos 1 --dry-run)" 'nginx:1.27-alpine'
check "$(kramecs_test rollback pedidos 1)" 'active: 3'
status="$(kramecs_test status pedidos)"
check "$status" 'running: 1'
task="$(local_aws ecs list-services --cluster demo --query 'serviceArns[0]')"
arn="$(local_aws ecs describe-services --cluster demo --services "$task" --query 'services[0].taskDefinition')"
check "$(local_aws ecs describe-task-definition --task-definition "$arn" --query 'taskDefinition.containerDefinitions[0].image')" 'nginx:1.27-alpine'
check "$(kramecs_test history pedidos)" 'from: 1'
[[ -n "$etag" && "$etag" != "$(local_aws s3api head-object --bucket kramecs-demo --key "$key" --query ETag)" ]]
if kramecs_test uninstall pedidos >/dev/null 2>&1; then echo "Se omitió la confirmación"; exit 1; fi
check "$(kramecs_test uninstall pedidos --yes)" 'active: null'
check "$(kramecs_test status pedidos)" 'cloudFormation: null'
check "$(kramecs_test history pedidos)" 'revision: 4'
[[ "$(local_aws ecs list-tasks --cluster demo --desired-status RUNNING --query 'length(taskArns)')" == 0 ]]
echo 'OK · Floci · instalación, actualización, idempotencia, rollback, historial y desinstalación'

# 0.2 · tres servicios, dos rutas, un ALB y dos políticas independientes.
test_vpc="$(local_aws ec2 create-vpc --cidr-block 10.77.0.0/16 --query Vpc.VpcId)"
net1="$(local_aws ec2 create-subnet --vpc-id "$test_vpc" --availability-zone us-east-1a --cidr-block 10.77.1.0/24 --query Subnet.SubnetId)"
net2="$(local_aws ec2 create-subnet --vpc-id "$test_vpc" --availability-zone us-east-1b --cidr-block 10.77.2.0/24 --query Subnet.SubnetId)"
alb_sg="$(local_aws ec2 create-security-group --group-name demo-alb --description ALB --vpc-id "$test_vpc" --query GroupId)"
task_sg="$(local_aws ec2 create-security-group --group-name demo-task --description ECS --vpc-id "$test_vpc" --query GroupId)"
local_aws ec2 authorize-security-group-ingress --group-id "$task_sg" --protocol tcp --port 80 --source-group "$alb_sg" >/dev/null
isolated "$tool" create "$tmp/tienda" --multi
sed -e "s/:4566/:$port/" -e "s/vpc-aaaaaaaa/$test_vpc/" -e "s/subnet-aaaaaaaa/$net1/" \
    -e "s/subnet-bbbbbbbb/$net2/" -e "s/sg-aaaaaaaa/$alb_sg/" -e "s/sg-bbbbbbbb/$task_sg/" \
    "$tmp/tienda/kramecs.yaml" > "$tmp/multi.yaml"
multi() {
    isolated "$tool" -C "$tmp/tienda" --config "$tmp/multi.yaml" --env dev --timeout 40 "$@"
}
equals() {
    if [[ "$1" != "$2" ]]; then printf 'Resultado <%s>, esperado <%s>\n' "$1" "$2" >&2; exit 1; fi
}
check "$(multi lint)" 'valid: true'
check "$(multi install tienda)" 'active: 1'
status="$(multi status tienda)"
echo "$status"
for component in api web worker; do check "$status" "  $component:"; done
stack="$(multi template | awk '/^  ServiceNameApi:/ {getline; print $2}' | sed 's/-api$//')"
[[ "$stack" == kramecs-dev-tienda-* ]]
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
echo 'OK · tres servicios · reglas y target groups enlazados · políticas CPU y memoria'
change=(--set services.worker.replicas=2 --set services.api.autoscaling.max=6 --set-string 'services.api.ingress.path=/v2/*')
check "$(multi diff tienda "${change[@]}")" 'MaxCapacity'
check "$(multi upgrade tienda "${change[@]}")" 'active: 2'
equals "$(ecs_field "$worker" runningCount)" 2
equals "$(scalable "ScalableTargets[?ResourceId=='service/demo/$api'].MaxCapacity | [0]")" 6
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/v2/*'
check "$(multi deploy tienda "${change[@]}")" 'changes: []'
check "$(multi rollback tienda 1)" 'active: 3'
equals "$(ecs_field "$worker" runningCount)" 1
equals "$(scalable "ScalableTargets[?ResourceId=='service/demo/$api'].MaxCapacity | [0]")" 4
equals "$(rule_field 10 'Conditions[0].Values[0]')" '/api/*'
check "$(multi history tienda)" 'from: 1'
echo 'OK · actualización y rollback conjuntos de ruta, límites y réplicas'

# Una segunda release añade su propia regla y usa el listener de tienda.
sed '/^    alb:$/,$d' "$tmp/multi.yaml" > "$tmp/shared.yaml"
printf '    alb:\n      vpcId: %s\n      listenerArn: "%s"\n' "$test_vpc" "$listener" >> "$tmp/shared.yaml"
shared() {
    isolated "$tool" -C "$tmp/tienda" --config "$tmp/shared.yaml" --env dev --timeout 40 "$@"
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
echo 'OK · listener compartido · alta de un servicio y borrado aislado de la segunda release'

# Inyectar varias ventanas en CloudWatch y observar el resultado en ECS.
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
echo "OK · CPU simulada al 95 % · API de 1 a $count tareas, web y worker en 1"
web_count="$(scale_out "$web" MemoryUtilization 3)"
equals "$(ecs_field "$worker" desiredCount)" 1
echo "OK · memoria simulada al 95 % · web de 1 a $web_count tareas, worker en 1"
check "$(multi upgrade tienda --set services.worker.replicas=2)" 'active: 4'
[[ "$(ecs_field "$api" desiredCount)" -ge "$count" ]]
[[ "$(ecs_field "$web" desiredCount)" -ge "$web_count" ]]
check "$(multi uninstall tienda --yes)" 'active: null'
equals "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" 0
equals "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" 0
equals "$(scalable 'length(ScalableTargets)')" 0
equals "$(policies 'length(ScalingPolicies)')" 0
equals "$(local_aws ecs list-tasks --cluster demo --desired-status RUNNING --query 'length(taskArns)')" 0
echo 'OK · limpieza del ALB, los grupos de destino, las políticas y las tareas'
