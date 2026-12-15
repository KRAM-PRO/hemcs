# Guía de kramecs 1.0.0

CLI autónoma en Rust para desplegar uno o varios servicios de Amazon ECS Fargate Linux en una release. Puedes compartir un Application Load Balancer (ALB) y definir escalado automático por servicio. Cada release tiene un stack de CloudFormation, un historial y un rollback conjunto. El binario incluye MiniJinja, soporte YAML y el SDK de AWS para Rust.

Los comandos se ejecutan desde la raíz del proyecto. Si has clonado el repositorio, sigue antes las instrucciones de [instalación](../README.md). Consulta también [verificación y despliegues progresivos](despliegues.md) y [charts y ECR](charts.md).

## Primer minuto sin conectarte a AWS

Desde la carpeta del proyecto, en macOS con Apple Silicon, ejecuta lo siguiente.

```bash
./bin/kramecs --version
./bin/kramecs -C examples/pedidos lint
./bin/kramecs -C examples/pedidos template --manifest
./bin/kramecs -C examples/pedidos template --env prod --set replicas=4
./bin/kramecs -C examples/pedidos deploy pedidos --dry-run
```

Para crear tu propio chart desde cero usa `./bin/kramecs create mi-api`. Obtendrás una carpeta nueva con estos archivos.

```text
mi-api/
├── Chart.yaml               # API, nombre y versión
├── kramecs.yaml             # Destinos, red y roles
├── values.yaml              # Valores base
├── values-dev.yaml
├── values-prod.yaml
└── templates/
    └── service.yaml         # Jinja que produce un Service de kramecs
```

`-C` indica la carpeta del proyecto. Si se omite, se usa el directorio actual. `--config` cambia el archivo de destinos. `--env` tiene el valor inicial `dev`. Los archivos indicados mediante `-f` y `--config` se resuelven desde el directorio de ejecución.

## Configuración en YAML

`kramecs` combina los valores en este orden, de menor a mayor prioridad.

1. `values.yaml` y, si existe, `values-<entorno>.yaml`.
2. Archivos `-f` en el orden indicado.
3. `--set ruta=valor`, que interpreta el valor como YAML.
4. `--set-string ruta=texto`, que conserva la cadena literal.

Fusiona mapas recursivamente. Las listas y los escalares se sustituyen. Si una clave no se usa en la plantilla, cambiarla no modifica los recursos.

```yaml
# ejemplo de valores adicionales para -f equipo.yaml
replicas: 2
cpu: 512
memory: 1024
environment:
  LOG_LEVEL: warn
secrets:
  DB_PASSWORD: arn:aws:ssm:eu-west-1:123456789012:parameter/pedidos/db
```

Las expresiones disponibles en la plantilla incluyen `{{ release }}`, `{{ env }}`, `{{ chart.version }}` y `{{ values.replicas }}`. Se permiten condiciones y bucles de MiniJinja. `tojson` sirve para insertar cadenas y mapas escapados en YAML. Las variables ausentes producen errores. El formato `kramecs.io/v1alpha1` usa su propio esquema. Las plantillas Go de charts de Kubernetes requieren adaptación.

Cada manifiesto `Service` define un contenedor y un puerto TCP. El validador comprueba nombres, recursos Fargate, réplicas, roles, subredes, grupos de seguridad, rutas, políticas de escalado y referencias a secretos. `lint` comprueba la estructura local, sin consultar permisos ni existencia en AWS.

**No incluyas contraseñas en los valores, variables normales ni opciones de la consola.** La configuración efectiva se guarda en S3 y se puede leer con `get`. En `secrets` se admiten identificadores ARN de Secrets Manager o Parameter Store. ECS recibe las referencias. La tarea necesita permisos para resolverlas.

## Un chart con varios servicios

`examples/tienda` combina una API, una web y un worker. Prueba los siguientes comandos sin conexión. El último crea un chart editable en una carpeta nueva.

```bash
./bin/kramecs -C examples/tienda lint
./bin/kramecs -C examples/tienda template --manifest
./bin/kramecs -C examples/tienda template --env prod
./bin/kramecs -C examples/tienda deploy tienda --dry-run --set services.worker.replicas=2
./bin/kramecs create mi-tienda --multi
```

| Servicio | Ruta en dev | Tareas | Objetivo |
|---|---|---|---|
| `api` | `/api/*`, prioridad 10 | 1 a 4 | CPU del 60 % |
| `web` | `/*`, prioridad 100 | 1 a 3 | Memoria del 75 % |
| `worker` | Sin ALB | 1 | Capacidad fija |

El worker usa una imagen de ejemplo. Sustitúyela por la de tu consumidor. El archivo [values.yaml](../examples/tienda/values.yaml) contiene el mapa completo. Así se configura la API.

```yaml
services:
  api:
    image: nginxdemos/hello:plain-text
    cpu: 256
    memory: 512
    replicas: 1
    port: 80
    ingress:
      priority: 10
      path: /api/*
      healthCheckPath: /
      gracePeriodSeconds: 30
    autoscaling:
      min: 1
      max: 4
      targetCPU: 60
      scaleOutCooldown: 60
      scaleInCooldown: 180
```

La [plantilla Jinja](../examples/tienda/templates/services.yaml) genera un documento YAML por entrada. Para añadir un servicio, añade otra clave al mapa. Para excluirlo en un entorno, asigna `null` a esa clave en `values-<entorno>.yaml`. Una actualización que excluya un servicio lo elimina del stack. Revisa antes el resultado con `diff`.

Puedes usar varios archivos `templates/*.yaml` o `*.yml` y separar los documentos con `---`. Usa un `metadata.name` único y estable por servicio. Cambiarlo cambia la identidad del recurso. Los charts de un servicio siguen funcionando. `template --manifest` imprime los documentos Service y `template` genera un único YAML de CloudFormation. La plantilla se envía directamente a CloudFormation, con un límite de 51 200 bytes y un pequeño margen reservado para la revisión.

### Balanceador y rutas

En [kramecs.yaml](../examples/tienda/kramecs.yaml), configura `alb` dentro de cada entorno con rutas. Para crear un ALB propio, añade este bloque al mismo nivel que `cluster`.

```yaml
alb:
  vpcId: vpc-aaaaaaaa
  scheme: internal
  subnets: [subnet-aaaaaaaa, subnet-bbbbbbbb]
  securityGroups: [sg-aaaaaaaa]
```

El listener usa HTTP en el puerto 80. Al definir `certificateArn` con un certificado de ACM se usa HTTPS en el 443. `port` permite cambiar el puerto. El esquema por defecto es `internal`. Para un ALB público usa `internet-facing` y subredes públicas. Selecciona al menos dos subredes en zonas de disponibilidad distintas de la misma VPC. Configura los grupos de seguridad para admitir clientes en el listener y tráfico del ALB al puerto de las tareas. El chart utiliza los grupos indicados y deja sus reglas bajo tu control.

Para compartir un listener existente usa únicamente estos campos.

```yaml
alb:
  vpcId: vpc-aaaaaaaa
  listenerArn: arn:aws:elasticloadbalancing:eu-west-1:123456789012:listener/app/tienda/0123456789abcdef/0123456789abcdef
```

Cada `ingress` crea una regla y un grupo de destinos HTTP de tipo `ip`. `path` y el `host` opcional seleccionan las peticiones. El ALB conserva la ruta de la petición. `healthCheckPath` comprueba el estado del servicio y acepta respuestas 200–399. `gracePeriodSeconds` da tiempo de arranque a las tareas. Sin `ingress` el servicio queda fuera del ALB.

Las prioridades van del 1 al 50 000. Se evalúan primero las menores. Reserva prioridades libres en listeners compartidos. `lint` detecta prioridades y combinaciones de host y ruta duplicadas dentro del chart. Para intercambiar dos prioridades ocupadas, mueve primero una regla a una prioridad libre en una revisión intermedia. El listener creado por la release responde 404 cuando ninguna regla coincide. Si reutilizas un listener, desinstalar la release elimina solo sus propias reglas y grupos de destino del ALB. Mantén activo el stack propietario mientras otras releases dependan de él.

### Escalado por servicio

`autoscaling` crea un objetivo de Application Auto Scaling y una política de seguimiento por métrica. Admite `targetCPU`, `targetMemory` o ambos, en porcentajes enteros de 1 a 100. Se exige `1 ≤ min ≤ replicas ≤ max ≤ 5000`. Los tiempos de espera predeterminados son 60 segundos para aumentar capacidad y 300 para reducirla.

`replicas` fija la capacidad inicial. Si se mantiene el escalado y ese valor sigue igual, actualizar otro aspecto del chart conserva la capacidad elegida por Auto Scaling. El rollback restaura la configuración de la revisión, incluidas rutas y políticas. La capacidad instantánea puede variar según la carga. Para volver a una capacidad fija, retira `autoscaling` y define `replicas`.

`status` presenta los contadores de ECS y la configuración de la revisión por servicio, además del ARN del listener y el DNS de un ALB propio. En releases de un solo servicio conserva la clave `ecs`. En las de varios usa `services`.

### Probar una actualización y volver atrás

Una vez configurado el destino de `mi-tienda`, puedes cambiar el límite de la API y las réplicas del worker en una sola revisión. La secuencia presupone una instalación nueva. Si solo quieres probar en Floci, el script de la siguiente sección prepara un entorno aislado y ejecuta el ciclo completo.

```bash
./bin/kramecs -C mi-tienda install tienda
./bin/kramecs -C mi-tienda diff tienda --set services.api.autoscaling.max=6 --set services.worker.replicas=2
./bin/kramecs -C mi-tienda upgrade tienda --set services.api.autoscaling.max=6 --set services.worker.replicas=2
./bin/kramecs -C mi-tienda status tienda
./bin/kramecs -C mi-tienda rollback tienda 1
./bin/kramecs -C mi-tienda history tienda
```

<a id="pruebas-de-trafico"></a>

## Tráfico HTTP y HTTPS con Floci y Docker

Ejecuta [tests/floci-http.sh](../tests/floci-http.sh) desde la carpeta del proyecto para probar el listener del ALB con tres tareas Docker. Necesitas Docker con contenedores Linux, Bash, curl, jq, AWS CLI v2 y el binario de kramecs. Para HTTPS instala también OpenSSL 3. El script utiliza `bin/kramecs` o el ejecutable que indiques en `KRAMECS_BIN`.

```bash
bash tests/floci-http.sh
bash tests/floci-http.sh --https
```

La prueba usa `floci/floci:2.7.0` y construye una imagen de diagnóstico a partir de `python:3.12-slim`. Floci obtiene acceso al socket de Docker para crear las tareas. Ejecuta la prueba en un Docker local de confianza. Solo se publican en el equipo dos puertos dinámicos de `127.0.0.1`, uno para la API de Floci y otro para el listener. Las tareas mantienen sus puertos dentro de la red de Docker. Se utilizan credenciales ficticias y almacenamiento temporal.

En un Mac con Apple Silicon, si Docker Hub no está disponible y ya tienes `python:3.12-slim`, también puedes ejecutar Floci dentro de Docker usando su [binario oficial Linux ARM64](https://github.com/floci-io/floci/releases/tag/2.7.0). Este fue el método utilizado en la prueba local. El script verifica el SHA-256 antes de arrancar Floci.

```bash
mkdir -p bin
curl -fLSs --proto '=https' https://github.com/floci-io/floci/releases/download/2.7.0/floci-aws-linux-arm64 -o bin/floci-aws-linux-arm64
chmod +x bin/floci-aws-linux-arm64
FLOCI_LINUX_BIN="$PWD/bin/floci-aws-linux-arm64" bash tests/floci-http.sh
FLOCI_LINUX_BIN="$PWD/bin/floci-aws-linux-arm64" bash tests/floci-http.sh --https
```

### Cómo se verifica HTTPS

Con `--https` el script solicita un certificado para `tienda.test` y `otro.test` en [ACM de Floci](https://floci.io/floci/services/acm/). Añade su ARN al destino temporal del chart y comprueba que el listener HTTPS del puerto 443 lo utiliza. Docker publica ese puerto en un puerto dinámico de la interfaz local. El ALB termina TLS y reenvía las peticiones a los destinos por HTTP.

OpenSSL comprueba la cadena, el dominio y la huella SHA-256 del certificado antes de la primera petición y después del rollback. Curl utiliza la CA temporal de Floci y resuelve los nombres a `127.0.0.1` solo para la prueba. El script comprueba que `invalido.test` falla en TLS. El host `otro.test` está cubierto por el certificado y permite comprobar el 404 del ALB cuando las reglas exigen `tienda.test`. Se elimina el certificado al terminar. El llavero y la configuración DNS del equipo permanecen intactos.

### Qué comprueba cada ejecución

1. Instala el chart `examples/tienda` con ECS en modo Docker. La prueba sustituye las imágenes de ejemplo por un [servidor de diagnóstico](../tests/http/server.py) con una identidad distinta por proceso y servicio. Las rutas iniciales son las del chart.
2. Espera el estado `healthy` de ambos grupos de destino y contrasta sus direcciones IP y puertos con Docker. Acelera las comprobaciones de salud en Floci para reducir la espera local.
3. Envía 15 peticiones al listener entre la instalación, la actualización y el rollback. Cada petición lleva un identificador que se coteja con la respuesta y los registros de los tres contenedores. Verifica método, ruta, parámetros y cuerpo. En una respuesta fija 404 comprueba que ningún contenedor reciba la petición.
4. Desinstala la release, verifica que no haya tareas activas ni recursos del ALB y retira los recursos temporales de Docker.

| Fase | Petición | Resultado esperado |
|---|---|---|
| Inicial | `/api/`, `/api/productos/42?...` y POST a `/api/pedidos?...` | API |
| Inicial | `/`, `/assets/logo.svg`, `/api`, `/apiary` y `/worker/tarea` | Web |
| Actualización | `tienda.test/v2/productos` | API |
| Actualización | `tienda.test/api/productos` y `tienda.test/` | Web |
| Actualización | `otro.test/v2/productos` | 404 del ALB |
| Rollback | `/api/productos` | API |
| Rollback | `/v2/productos` y `/` | Web |

**Atención a la barra final.** La regla `/api/*` requiere la barra tras `api`. La ruta exacta `/api` cae en la regla general `/*` de la web. El worker carece de ruta. Quedan fuera de esta prueba las imágenes de aplicación, el cifrado entre el ALB y las tareas y el funcionamiento de una VPC de AWS.

## Prueba de gestión y escalado con Floci en modo simulado

Requiere Bash, curl, AWS CLI v2 reciente y Floci 2.7.0. AWS CLI se usa exclusivamente en la prueba para preparar recursos y comprobar el resultado por una vía independiente. El script acepta el binario nativo de Floci o inicia Docker sin montar su socket. Selecciona una opción.

```bash
# Floci instalado localmente
FLOCI_BIN=/ruta/a/floci-aws KRAMECS_BIN="$PWD/bin/kramecs" bash tests/floci.sh

# Con Docker
KRAMECS_BIN="$PWD/bin/kramecs" bash tests/floci.sh
```

Si Docker no puede descargar la imagen, en un Mac con Apple Silicon puedes usar el [binario oficial de Floci 2.7.0](https://github.com/floci-io/floci/releases/tag/2.7.0). Estos pasos verifican el SHA-256 de esa versión antes de ejecutarla.

```bash
mkdir -p bin
curl -fLSs --proto '=https' https://github.com/floci-io/floci/releases/download/2.7.0/floci-aws-darwin-arm64 -o bin/floci-aws
echo '92942cac5540860f73e75cf34fb519bb0a86303425ddd991544e9d24c2d3e418  bin/floci-aws' | shasum -a 256 -c - &&
  chmod +x bin/floci-aws &&
  FLOCI_BIN="$PWD/bin/floci-aws" KRAMECS_BIN="$PWD/bin/kramecs" bash tests/floci.sh
```

La prueba crea un entorno temporal en `127.0.0.1:14577`. Puedes escoger otro puerto con `FLOCI_TEST_PORT`. Usa credenciales ficticias y un directorio de configuración vacío. Prepara un bucket versionado y un clúster, descubre la red simulada y genera un proyecto de prueba.

La prueba de un servicio verifica la instalación, el rechazo de una segunda instalación, las diferencias, el cambio de imagen, la repetición sin cambios, el rollback y la desinstalación. También comprueba la imagen restaurada directamente en ECS y que S3 rechace una escritura con un ETag obsoleto.

La prueba de `tienda` consulta ECS, ELBv2 y Application Auto Scaling para verificar los tres servicios, las dos rutas, los grupos de destino y las políticas de CPU y memoria. Cambia simultáneamente ruta, límite de escalado y réplicas y comprueba su restauración con `rollback`. Otra release comparte el listener, añade un servicio y se elimina sin borrar las rutas originales.

La prueba inyecta en CloudWatch una métrica de CPU al 95 % para la API y comprueba que solo ella aumenta su capacidad. Después inyecta una de memoria al 95 % para la web. Verifica que actualizar el worker conserva las capacidades alcanzadas por ambas políticas. Al terminar comprueba el borrado de recursos, detiene el emulador y limpia la carpeta temporal.

El [modo simulado de ECS de Floci](https://floci.io/floci/services/ecs/) responde a las operaciones de gestión sin iniciar contenedores. Floci puede conservar contadores antiguos para servicios inactivos. La prueba comprueba `ListTasks` y la CLI omite esos contadores. Para validar el enrutamiento del [ALB de Floci](https://floci.io/floci/services/elb/) con tráfico HTTP, usa la prueba Docker de la sección anterior.

## Preparar un destino de AWS

Los datos del ejemplo son ficticios. El perfil `dev` apunta al emulador local. El entorno `prod` ilustra los campos para AWS. Antes de ejecutar cualquier operación remota, edita `kramecs.yaml` o usa `--config` con un archivo local.

- Cada entorno declara una cuenta de 12 dígitos entre comillas, región, nombre de clúster, bucket de estado de la misma cuenta y región, rol de ejecución, subredes y grupos de seguridad. `taskRoleArn` permite asignar un rol propio a la aplicación. La CLI verifica la identidad con STS.
- En AWS omite `endpoint`. Usa un perfil o las credenciales de la cadena del SDK. Con `endpoint` únicamente se acepta una dirección IP de bucle local por HTTP con puerto y se usan credenciales ficticias.
- Crea previamente el clúster, la red, los roles y un bucket S3 privado con versionado. La salida a ECR, CloudWatch Logs y los demás servicios necesarios depende de la red elegida. `publicIp` vale `false` de forma predeterminada.
- El principal de despliegue necesita consultar la cuenta, leer y escribir su historial en S3, listar el prefijo, consultar y gestionar los stacks, describir servicios y gestionar los recursos declarados en la plantilla, incluidos los permisos necesarios para pasar los roles de tarea. Limita los permisos al entorno. El rol de ejecución necesita acceso a la imagen, los logs y los secretos utilizados.
- Si utilizas rutas o escalado, permite gestionar los recursos declarados de ELBv2 y Application Auto Scaling. Comprueba los roles vinculados al servicio para ECS y Application Auto Scaling, y los permisos para crearlos si aún no existen.
- Para un registro ECR privado en la misma región, `kramecs` resuelve el tag con `ecr:DescribeImages` y fija el digest. Para otros registros en AWS indica `image.digest` en `pedidos` como `sha256:` seguido de 64 dígitos hexadecimales. En `tienda` escribe la referencia completa en cada `services.<nombre>.image` con el formato `repositorio@sha256:<64 dígitos hexadecimales>`. El emulador permite etiquetas de ejemplo sin descargar imágenes.
- Por cada servicio se crean una definición de tarea, un servicio ECS y un grupo de logs. El grupo se conserva al borrar el stack, con retención de eventos de 14 días. El ejemplo `pedidos` funciona sin balanceador. `tienda` crea un ALB en `dev` y usa un listener externo en `prod`. Las operaciones en AWS pueden generar costes por los balanceadores, las tareas y los demás recursos.

## Flujo de una release

Una vez configurado el destino, desde la raíz del proyecto puedes usar estos comandos. `plan` y `diff` realizan lecturas. Los comandos de despliegue y borrado modifican el destino seleccionado.

```bash
./bin/kramecs -C mi-api plan pedidos
./bin/kramecs -C mi-api install pedidos
./bin/kramecs -C mi-api upgrade pedidos --set replicas=2
./bin/kramecs -C mi-api status pedidos
./bin/kramecs -C mi-api history pedidos
./bin/kramecs -C mi-api get pedidos 1
./bin/kramecs -C mi-api rollback pedidos 1 --dry-run
./bin/kramecs -C mi-api rollback pedidos 1
./bin/kramecs -C mi-api uninstall pedidos --yes
```

`deploy` equivale a `upgrade --install`. Cada invocación usa los valores especificados en esa ejecución. Para conservar cambios ponlos en el YAML del entorno. `template` y `install/upgrade/deploy --dry-run` funcionan sin conexión y pueden mostrar tags pendientes de resolución. `rollback --dry-run` lee el historial remoto. El resultado estructurado se escribe en YAML por stdout y el progreso por stderr.

## Estado y recuperación

El stack pertenece a una release identificada por cuenta, región, clúster, entorno, nombre y bucket. No se adoptan stacks externos. Evita cambiar el bucket de una release en uso. `plan` compara los recursos con la última revisión activa de S3 y muestra las rutas afectadas. No detecta cambios manuales completos ni crea Change Sets. La ejecución usa las API de creación, actualización y borrado de CloudFormation.

El objeto `kramecs/v1/<cuenta>/<región>/<clúster>/<entorno>/<release>/history.yaml` guarda los valores efectivos, el manifiesto, la plantilla, las revisiones y el resultado. Las escrituras condicionales reservan una revisión pendiente y evitan sobrescribir una edición concurrente. El historial completo se reescribe al actualizar. Limita el acceso a S3 y planifica la retención de versiones del bucket.

Una actualización sin diferencias no consume revisión. El despliegue rolling activa el circuit breaker de ECS. Se confirma la revisión cuando CloudFormation ha terminado y todos los servicios están activos, usan la definición prevista y tienen tantas tareas en ejecución como las deseadas, sin tareas pendientes. Para cada servicio con escalado se comprueba que el recuento deseado esté dentro de sus límites. Un rollback manual aplica la plantilla guardada como nueva revisión. No recupera datos externos, migraciones, imágenes eliminadas ni el contenido histórico de un secreto rotado.

Si se interrumpe una operación, comprueba `status` y los eventos de CloudFormation. `resume pedidos` espera el resultado sin reenviar la operación. Puedes ajustar `--timeout` en segundos. Usa `resume pedidos --retry` solo si confirmas que la solicitud no se aplicó. `resume pedidos --abandon` cierra el intento como fallido tras comprobar el estado previo del stack. No lo uses mientras otro proceso siga trabajando. Si la primera creación termina en `ROLLBACK_COMPLETE`, revisa el fallo y elimina ese stack mediante `uninstall --yes` antes de reinstalar.

## Compilación y pruebas de Rust

```bash
cargo build --locked --release
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Se incluye `Cargo.lock`. La compilación genera `target/release/kramecs`. El [mapa de módulos y pruebas](desarrollo.md) describe la organización del proyecto. Esta versión se ha probado en macOS arm64 con Floci local. Queda pendiente su validación en una cuenta AWS de pruebas.
