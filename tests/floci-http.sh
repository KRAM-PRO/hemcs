#!/usr/bin/env bash
# Real HTTP or HTTPS through the listener created by kramecs.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$*" in
    "") scheme=http; port=80 ;;
    --https) scheme=https; port=443; command -v openssl >/dev/null ;;
    *) echo "Uso: bash tests/floci-http.sh [--https]" >&2; exit 2 ;;
esac
for dependency in docker curl aws jq; do command -v "$dependency" >/dev/null; done
tool="${KRAMECS_BIN:-$PWD/bin/kramecs}"
[[ -x "$tool" ]] || { echo "Indica KRAMECS_BIN con la ruta del ejecutable." >&2; exit 1; }
tmp="$(mktemp -d)"
run="kramecs-http-$(date +%s)-$$"
image="kramecs-http:$run"
net=""
vpc=""
floci=""
endpoint=""
registry_opts=()
registry_image=""
registry_test="${KRAMECS_REGISTRY:-0}"
cleanup() {
    local rc=$? cid
    trap - EXIT
    set +e
    if [[ -n "$floci" ]]; then
        if [[ "$rc" -ne 0 ]]; then
            echo "Diagnóstico de esta prueba" >&2
            docker logs --tail 45 "$floci" >&2
            docker ps -a --filter "ancestor=$image" --format '{{.ID}} {{.Status}}' >&2
        fi
        docker rm -f "$floci" >/dev/null
    fi
    if docker image inspect "$image" >/dev/null 2>&1; then
        for cid in $(docker ps -aq --filter "ancestor=$image" --filter "label=kramecs.test=$run"); do
            docker rm -f "$cid" >/dev/null || rc=1
        done
        docker image rm "$image" >/dev/null || rc=1
    fi
    if [[ "$registry_test" == 1 && -n "$net" ]]; then
        local volume
        for cid in $(docker ps -aq --filter "network=$run" --filter "name=$run-registry"); do
            volume="$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/var/lib/registry"}}{{.Name}}{{end}}{{end}}' "$cid")"
            docker rm -f "$cid" >/dev/null || rc=1
            if [[ "$volume" == *ecr-registry-data* ]]; then docker volume rm "$volume" >/dev/null || rc=1; fi
        done
        if [[ -n "$registry_image" ]]; then docker image rm "$registry_image" >/dev/null || rc=1; fi
    fi
    if [[ -n "$net" ]]; then docker network rm "$net" >/dev/null || rc=1; fi
    # Floci can leave a separate bridge for the ephemeral VPC on shutdown.
    if [[ "$vpc" =~ ^vpc-[0-9a-f]+$ ]]; then
        local bridge="floci-aws-vpc-4566-us-east-1-$vpc"
        if ! grep -Fxq "$bridge" "$tmp/before" && docker network inspect "$bridge" >/dev/null 2>&1; then
            docker network rm "$bridge" >/dev/null || rc=1
        fi
    fi
    rm -rf -- "$tmp"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
docker network ls --format '{{.Name}}' > "$tmp/before"
docker build --network=none --pull=false --label "kramecs.test=$run" -q -t "$image" tests/http
net="$(docker network create "$run")"
if [[ "$registry_test" == 1 ]]; then
    if [[ -n "$(docker volume ls -q --filter name=ecr-registry-data)" ]]; then
        echo "Ya hay datos de ECR de Floci. Usa un motor aislado para esta prueba." >&2; exit 1
    fi
    registry_opts=(-e "FLOCI_SERVICES_ECR_REGISTRY_CONTAINER_NAME=$run-registry" -e "FLOCI_SERVICES_ECR_DOCKER_NETWORK=$run")
    if [[ -n "${REGISTRY_LINUX_BIN:-}" ]]; then
        mkdir "$tmp/registry"
        cp "$REGISTRY_LINUX_BIN" "$tmp/registry/registry"
        printf 'version: 0.1\nstorage:\n  filesystem:\n    rootdirectory: /var/lib/registry\nhttp:\n  addr: :5000\n' > "$tmp/registry/registry.yml"
        printf '%s\n' 'FROM python:3.12-slim' 'COPY registry /usr/local/bin/registry' 'COPY registry.yml /etc/registry.yml' 'ENTRYPOINT ["registry","serve","/etc/registry.yml"]' > "$tmp/registry/Dockerfile"
        registry_image="kramecs-test-registry:$run"
        docker build --network=none --pull=false -q -t "$registry_image" "$tmp/registry"
        registry_opts+=(-e "FLOCI_SERVICES_ECR_REGISTRY_IMAGE=$registry_image")
    fi
fi
runtime=(floci/floci:2.7.0)
mounts=()
if [[ -n "${FLOCI_LINUX_BIN:-}" ]]; then
    # Verified release binary as an alternative to the image on Docker Hub.
    case "$(docker info --format '{{.Architecture}}')" in
        arm64|aarch64) hash=379c7f9f40c31bb267af87478d85caff659ae1fa77fd1523e83763bbbe5a97fa ;;
        amd64|x86_64) hash=ce417f693d03c28efb4f12048c3e60d48c14816d413e36a245c6e44624d8ecc1 ;;
        *) echo "Arquitectura de Docker no admitida" >&2; exit 1 ;;
    esac
    [[ -x "$FLOCI_LINUX_BIN" && "$FLOCI_LINUX_BIN" == /* ]] || exit 1
    printf '%s  %s\n' "$hash" "$FLOCI_LINUX_BIN" | shasum -a 256 -c -
    mounts=(--mount "type=bind,src=$FLOCI_LINUX_BIN,dst=/opt/floci,readonly")
    runtime=(python:3.12-slim /opt/floci)
fi
floci="$(docker run -d --name "$run" --network "$run" \
    -p 127.0.0.1::4566 -p "127.0.0.1::$port" \
    -e FLOCI_TLS_AWS_HTTPS_PORT=0 \
    --mount type=bind,src=/var/run/docker.sock,dst=/var/run/docker.sock \
    -e QUARKUS_HTTP_HOST=0.0.0.0 -e FLOCI_SECURITY_ALLOW_UNSAFE_NETWORK_EXPOSURE=true \
    -e FLOCI_STORAGE_MODE=memory \
    -e FLOCI_SERVICES_UI_ENABLED=false -e FLOCI_TELEMETRY_ENABLED=false \
    -e FLOCI_SERVICES_ECS_MOCK=false -e FLOCI_SERVICES_ECS_IMAGE_PULL_BEHAVIOR=prefer-cached \
    -e FLOCI_SERVICES_ECS_RECONCILE_CONTAINERS_ON_STARTUP=false \
    -e FLOCI_SERVICES_ECS_PUBLISH_AWSVPC_PORTS_TO_HOST=false \
    -e FLOCI_SERVICES_ELBV2_MAX_HEALTH_CHECK_INTERVAL_MILLIS=1000 \
    -e FLOCI_SERVICES_DOCKER_NETWORK="$run" -e FLOCI_SERVICES_ECS_DOCKER_NETWORK="$run" \
    ${registry_opts[@]+"${registry_opts[@]}"} \
    ${mounts[@]+"${mounts[@]}"} "${runtime[@]}")"
endpoint="http://$(docker port "$floci" 4566/tcp)"
address="$(docker port "$floci" "$port/tcp")"
[[ "$endpoint" == http://127.0.0.1:* && "$address" =~ ^127\.0\.0\.1:[0-9]+$ ]]
local_port="${address##*:}"
listener="$scheme://$address"
for _ in {1..100}; do
    if curl -q --noproxy '*' -fsS --max-time 2 "$endpoint/_localstack/health" 2>/dev/null | grep -q 'UP'; then break; fi
    [[ "$(docker inspect -f '{{.State.Running}}' "$floci")" == true ]] || exit 1
    sleep 0.3
done
curl -q --noproxy '*' -fsS --max-time 3 "$endpoint/_localstack/health" >/dev/null
echo "Floci 2.7.0 · API $endpoint · listener ALB $listener · ECS con Docker"
isolated() {
    env -i PATH="$PATH" HOME="$tmp" AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null \
        AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test AWS_DEFAULT_REGION=us-east-1 \
        AWS_EC2_METADATA_DISABLED=true AWS_PAGER="" AWS_ENDPOINT_URL="$endpoint" "$@"
}
local_aws() {
    isolated aws --endpoint-url "$endpoint" --region us-east-1 --output text "$@"
}
k() {
    local envs=("KRAMECS_TEST_ADDR=$address")
    if [[ "$scheme" == https ]]; then envs+=("KRAMECS_TEST_CA=$tmp/ca.pem" KRAMECS_TEST_HOST=tienda.test); fi
    isolated "${envs[@]}" "$tool" -C examples/tienda --config "$tmp/kramecs.yaml" --env dev --timeout 50 "$@"
}
[[ "$(local_aws sts get-caller-identity --query Account)" == 000000000000 ]]
local_aws ecs create-cluster --cluster-name demo >/dev/null
local_aws s3api create-bucket --bucket kramecs-demo >/dev/null
local_aws s3api put-bucket-versioning --bucket kramecs-demo --versioning-configuration Status=Enabled
vpc="$(local_aws ec2 create-vpc --cidr-block 10.77.0.0/16 --query Vpc.VpcId)"
net1="$(local_aws ec2 create-subnet --vpc-id "$vpc" --availability-zone us-east-1a --cidr-block 10.77.1.0/24 --query Subnet.SubnetId)"
net2="$(local_aws ec2 create-subnet --vpc-id "$vpc" --availability-zone us-east-1b --cidr-block 10.77.2.0/24 --query Subnet.SubnetId)"
alb_sg="$(local_aws ec2 create-security-group --group-name demo-alb --description ALB --vpc-id "$vpc" --query GroupId)"
task_sg="$(local_aws ec2 create-security-group --group-name demo-task --description ECS --vpc-id "$vpc" --query GroupId)"
local_aws ec2 authorize-security-group-ingress --group-id "$task_sg" --protocol tcp --port 80 --source-group "$alb_sg" >/dev/null
sed -e "s|http://127.0.0.1:4566|$endpoint|" -e "s/vpc-aaaaaaaa/$vpc/" -e "s/subnet-aaaaaaaa/$net1/" \
    -e "s/subnet-bbbbbbbb/$net2/" -e "s/sg-aaaaaaaa/$alb_sg/" -e "s/sg-bbbbbbbb/$task_sg/" \
    -e '/^  prod:$/,$d' examples/tienda/kramecs.yaml > "$tmp/kramecs.yaml"
if [[ "$registry_test" == 1 ]]; then
    source tests/http/registry.sh
    exit 0
fi
if [[ "$scheme" == https ]]; then
    # Both names are covered so the ALB's negative host rule is tested after TLS.
    cert="$(local_aws acm request-certificate --domain-name tienda.test \
        --subject-alternative-names otro.test --validation-method DNS --query CertificateArn)"
    local_aws acm get-certificate --certificate-arn "$cert" --output json > "$tmp/acm.json"
    jq -er .CertificateChain "$tmp/acm.json" > "$tmp/ca.pem"
    jq -er .Certificate "$tmp/acm.json" > "$tmp/leaf.pem"
    printf '      certificateArn: "%s"\n' "$cert" >> "$tmp/kramecs.yaml"
fi
values=(-f tests/http/values.yaml)
for component in api web worker; do values+=(--set-string "services.$component.image=$image"); done
k install tienda "${values[@]}"
dns="$(local_aws elbv2 describe-load-balancers --query 'LoadBalancers[0].DNSName')"
[[ -n "$dns" && "$dns" != None ]]
die() { echo "ERROR · $*" >&2; exit 1; }

# Only the listener's published port is used for the HTTP assertions.
echo "ALB $dns"
default_host="$dns"
if [[ "$scheme" == https ]]; then
    default_host=tienda.test
    lb="$(local_aws elbv2 describe-load-balancers --query 'LoadBalancers[0].LoadBalancerArn')"
    local_aws elbv2 describe-listeners --load-balancer-arn "$lb" --output json |
        jq -e --arg arn "$cert" '.Listeners | length == 1 and (.[0] |
            .Protocol == "HTTPS" and .Port == 443 and .Certificates[0].CertificateArn == $arn)' >/dev/null
fi
[[ "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" == 2 ]]
[[ "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" == 1 ]]
# Identify the three services and their target groups through ECS itself.
services=($(local_aws ecs list-services --cluster demo --query 'serviceArns[]'))
[[ ${#services[@]} == 3 ]] || die 'Se esperaban tres servicios'
local_aws ecs describe-services --cluster demo --services "${services[@]}" \
    --output json > "$tmp/services.json"
for role in api web worker; do
    jq -e --arg role "-$role" '.services[] | select(.serviceName | endswith($role)) |
        select(.runningCount == 1 and .pendingCount == 0)' "$tmp/services.json" > "$tmp/$role.json"
    if [[ "$role" == worker ]]; then
        jq -e '(.loadBalancers | length) == 0' "$tmp/$role.json" >/dev/null
    else
        jq -er '.loadBalancers | select(length == 1) | .[0].targetGroupArn' "$tmp/$role.json" > "$tmp/$role.tg"
    fi
done
[[ "$(cat "$tmp/api.tg")" != "$(cat "$tmp/web.tg")" ]]

# Floci can forward when every target is unhealthy. Require positive health,
# then match the IP and the port to the real Docker container of each service.
healthy() {
    local role="$1" arn target i
    arn="$(cat "$tmp/$role.tg")"
    for i in {1..35}; do
        target="$(local_aws elbv2 describe-target-health --target-group-arn "$arn" --output json)"
        if jq -er '.TargetHealthDescriptions | select(length == 1) | .[0] |
            select(.TargetHealth.State == "healthy" and .Target.Port == 80) |
            .Target.Id' <<< "$target" > "$tmp/$role.ip"; then return 0; fi
        sleep 1
    done
    die "Grupo de $role sin un destino sano. $target"
}
identify() {
    local cid role token ip count=0
    healthy api
    healthy web
    for role in api web worker; do : > "$tmp/$role.instance"; done
    for cid in $(docker ps --filter "ancestor=$image" -q); do
        docker logs "$cid" > "$tmp/startup"
        role="$(jq -sr 'map(select(.ready))[0].service' "$tmp/startup")"
        token="$(jq -sr 'map(select(.ready))[0].instance' "$tmp/startup")"
        [[ "$role" =~ ^(api|web|worker)$ && "$token" =~ ^[0-9a-f]{24}$ ]] || die "Identidad ausente en $cid"
        [[ ! -s "$tmp/$role.instance" ]] || die "Contenedor inesperado de $role"
        echo "$token" > "$tmp/$role.instance"
        echo "$cid" > "$tmp/$role.cid"
        if [[ "$role" != worker ]]; then
            ip="$(cat "$tmp/$role.ip")"
            docker inspect "$cid" | jq -e --arg ip "$ip" \
                '.[0].NetworkSettings.Networks | any(.[]; .IPAddress == $ip)' >/dev/null ||
                die "La IP de $role en el grupo de destino no pertenece al contenedor $cid"
            echo "OK · $role · Docker $cid · destino $ip:80 healthy"
        else
            echo "OK · $role · Docker $cid · sin grupo de destino"
        fi
        count=$((count+1))
    done
    [[ "$count" == 3 ]] || die "Hay $count contenedores en ejecución"
}

verify_tls() {
    local fingerprint served rc
    fingerprint="$(openssl x509 -in "$tmp/leaf.pem" -noout -fingerprint -sha256)"
    openssl s_client -connect "$address" -servername tienda.test -CAfile "$tmp/ca.pem" \
        -verify_hostname tienda.test -verify_return_error </dev/null > "$tmp/handshake" 2>"$tmp/ssl.log" ||
        { cat "$tmp/ssl.log" >&2; die "Negociación TLS fallida"; }
    served="$(openssl x509 -in "$tmp/handshake" -noout -fingerprint -sha256)"
    [[ "$served" == "$fingerprint" ]] || die 'El certificado presentado difiere del emitido por ACM'
    echo "OK · HTTPS 443 · cadena, nombre y huella SHA-256 del certificado de ACM local"
    rc=0
    curl -q -sS --noproxy '*' --max-time 6 --cacert "$tmp/ca.pem" \
        --resolve "invalido.test:$local_port:127.0.0.1" "https://invalido.test:$local_port/" \
        -o /dev/null 2>"$tmp/negative" || rc=$?
    [[ "$rc" == 60 ]] || { cat "$tmp/negative" >&2; die "Se esperaba rechazo por nombre de certificado. curl=$rc"; }
    echo "OK · TLS rechazó invalido.test antes de enviar HTTP"
}
total=0
probe() {
    local expected="$1" method="$2" uri="$3" host="${4:-$default_host}" body="${5:-}"
    local marker code role seen instance url="$listener"
    local args=()
    total=$((total+1))
    marker="$run-$total"
    if [[ "$method" == POST ]]; then args=(--data-binary "$body" -H 'Content-Type: application/json'); fi
    if [[ "$scheme" == https ]]; then
        url="https://$host:$local_port"
        args+=(--cacert "$tmp/ca.pem" --resolve "$host:$local_port:127.0.0.1")
    fi
    code="$(curl -q --noproxy '*' -sS --max-time 6 -o "$tmp/reply" -w '%{http_code}' \
        -X "$method" -H "Host: $host" -H "X-Kramecs-Probe: $marker" \
        ${args[@]+"${args[@]}"} "$url$uri")"
    if [[ "$expected" == 404 ]]; then
        [[ "$code" == 404 && "$(cat "$tmp/reply")" == 'Not found' ]] || die "Se esperaba 404 del ALB en $uri. HTTP $code"
    else
        instance="$(cat "$tmp/$expected.instance")"
        [[ "$code" == 200 ]] || die "HTTP $code en $uri. $(cat "$tmp/reply")"
        jq -e --arg role "$expected" --arg id "$instance" --arg uri "$uri" \
            --arg method "$method" --arg body "$body" --arg marker "$marker" \
            '.service == $role and .instance == $id and .method == $method and
             .path == $uri and .body == $body and .probe == $marker' "$tmp/reply" >/dev/null ||
            die "Se esperaba $expected en $uri. $(cat "$tmp/reply")"
    fi
    # Match the unique request ID in exactly one Docker log (zero for a fixed 404).
    for role in api web worker; do
        seen="$(docker logs "$(cat "$tmp/$role.cid")" |
            jq -s --arg marker "$marker" 'map(select(.probe == $marker)) | length')"
        if [[ "$role" == "$expected" ]]; then
            [[ "$seen" == 1 ]] || die "Falta la petición o está duplicada en $role"
        else
            [[ "$seen" == 0 ]] || die "La petición llegó también a $role"
        fi
    done
    echo "OK · $method $uri · Host ${host/$dns/ALB} · HTTP $code · $expected"
}

identify
if [[ "$scheme" == https ]]; then verify_tls; fi
k test tienda
probe web GET /
probe web GET /assets/logo.svg
probe api GET /api/
probe api GET '/api/productos/42?moneda=EUR&idioma=es'
probe api POST '/api/pedidos?prueba=1' "$default_host" '{"sku":"123","cantidad":2}'
probe web GET /api
probe web GET /apiary
probe web GET /worker/tarea

echo 'Cambio de ruta y restricción por host'
k upgrade tienda "${values[@]}" --set-string 'services.api.ingress.path=/v2/*' \
    --set "services.api.checks=[{path: /v2/check, contains: 'api'}]" \
    --set-string 'services.api.ingress.host=tienda.test' --set-string 'services.web.ingress.host=tienda.test'
identify
k test tienda
probe api GET /v2/productos tienda.test
probe web GET /api/productos tienda.test
probe web GET / tienda.test
probe 404 GET /v2/productos otro.test

echo 'Rollback de la revisión 1'
k rollback tienda 1
identify
if [[ "$scheme" == https ]]; then verify_tls; fi
probe api GET /api/productos
probe web GET /v2/productos
probe web GET /
echo "OK · $total peticiones verificadas en el listener y los registros de Docker"
if [[ "${KRAMECS_EXTENDED:-0}" == 1 ]]; then
    source tests/http/releases.sh
fi
k uninstall tienda --yes
if [[ "$scheme" == https ]]; then local_aws acm delete-certificate --certificate-arn "$cert"; fi
[[ "$(local_aws elbv2 describe-load-balancers --query 'length(LoadBalancers)')" == 0 ]]
[[ "$(local_aws elbv2 describe-target-groups --query 'length(TargetGroups)')" == 0 ]]
[[ "$(local_aws ecs list-tasks --cluster demo --query 'length(taskArns)')" == 0 ]]
[[ -z "$(docker ps --filter "ancestor=$image" -q)" ]] || die 'Quedan contenedores ECS activos'
echo 'OK · desinstalación sin tareas, destinos ni ALB activos'
