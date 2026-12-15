# Desarrollo y pruebas reproducibles

Los comandos parten de la raíz del proyecto. Se probaron con Rust 1.100, Docker Desktop para macOS arm64, Floci 2.7.0 y AWS CLI v2. La CLI de kramecs accede a AWS mediante el SDK para Rust. Los scripts de integración usan AWS CLI como cliente independiente para preparar datos y contrastar el resultado.

## Rust

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
export KRAMECS_BIN="$PWD/target/release/kramecs"
```

Si usas el ZIP compilado, define `KRAMECS_BIN="$PWD/bin/kramecs"` y expórtala. Cargo prohíbe `unsafe_code` en todos los objetivos propios. La misma restricción aparece en las raíces del ejecutable y de las pruebas de integración. El lector YAML es `serde-saphyr`. Los crates externos tienen sus propias directivas de compilación.

## Baterías de integración

| Orden | Cobertura |
|---|---|
| `bash tests/floci.sh` | ECS simulado, S3, concurrencia, idempotencia, rutas, listener compartido, CPU y memoria |
| `bash tests/floci-http.sh` | ECS con Docker, salud de destinos, GET, POST, host, actualización y rollback |
| `bash tests/floci-http.sh --https` | Certificado de ACM local, validación TLS, nombre incorrecto y las mismas rutas |
| `KRAMECS_EXTENDED=1 bash tests/floci-http.sh` | HTTP más fallos de aplicación, hooks, recuperación, variantes Blue/Green y Canary y reanudación |
| `bash tests/floci-registry.sh` | Publicación y descarga OCI en ECR con registro Docker, digest y subchart |
| `bash tests/aws-offline.sh` | Validación de los ejemplos AWS sin usar una cuenta ni llamar a la red |

Ejecuta cada batería Docker por separado. Utiliza Bash, curl, jq, AWS CLI v2, Docker con contenedores Linux y OpenSSL 3 para TLS. La ejecución predeterminada usa `floci/floci:2.7.0` y la imagen local `python:3.12-slim` para construir los contenedores de diagnóstico. La prueba ECR usa además el registro configurado en Floci. Si hay un volumen de datos de Registry preexistente, la prueba se detiene para conservarlo.

**Aislamiento.** Utiliza un motor Docker de pruebas de confianza. Floci necesita acceso al socket de Docker para crear las tareas y el registro. Escucha dentro de la red temporal con los puertos publicados en la interfaz local del host. El script desactiva la publicación de puertos individuales de ECS. Se usan una configuración vacía, claves ficticias y endpoints locales. Las tareas y redes temporales se eliminan al salir.

### Alternativa para Docker Hub sin acceso

Con `python:3.12-slim` ya disponible, sigue la [guía de Floci](guia.md#pruebas-de-trafico) para descargar su binario Linux. Usa `FLOCI_LINUX_BIN` para las pruebas con contenedores y `FLOCI_BIN` para el binario nativo del host en las pruebas simuladas. El script verifica el SHA-256 del binario Linux de Floci para la arquitectura del motor.

En la validación de macOS arm64 se usó el binario oficial [Distribution Registry 3.0.0 para Linux arm64](https://github.com/distribution/distribution/releases/tag/v3.0.0) en una segunda imagen local para probar ECR. El siguiente ejemplo requiere un motor arm64 y el fichero `bin/floci-aws-linux-arm64`.

```bash
export FLOCI_LINUX_BIN="$PWD/bin/floci-aws-linux-arm64"
mkdir -p bin/registry
curl -fLSs --proto '=https' https://github.com/distribution/distribution/releases/download/v3.0.0/registry_3.0.0_linux_arm64.tar.gz -o bin/registry/registry.tar.gz
echo '6c2ee1d135626fa42e0d6fb66a0e0f42e22439e5050087d04f4c5ff53655892e  bin/registry/registry.tar.gz' | shasum -a 256 -c - &&
  tar -xzf bin/registry/registry.tar.gz -C bin/registry registry &&
  REGISTRY_LINUX_BIN="$PWD/bin/registry/registry" bash tests/floci-registry.sh
```

### Variables de prueba

Para invocar directamente `kramecs test` en un Floci configurado con puertos dinámicos, define `KRAMECS_TEST_ADDR` como `127.0.0.1:puerto` del listener. Con HTTPS, `KRAMECS_TEST_HOST` indica el nombre del certificado si el chart no fija un host y `KRAMECS_TEST_CA` indica un archivo PEM local. Solo se usan en destinos con `endpoint` de bucle local. Los scripts de integración ya lo hacen por ti.

## Organización del código

| Módulo | Responsabilidad |
|---|---|
| [main.rs](../src/main.rs) | Argumentos, ciclo de release, cambios y confirmación de revisiones |
| [chart.rs](../src/chart.rs) | YAML, MiniJinja, validación y composición de subcharts |
| [stack.rs](../src/stack.rs) | CloudFormation, ALB, Fargate, logs y escalado |
| [aws.rs](../src/aws.rs) | SDK, identidad STS, estado, versiones de imagen y espera |
| [history.rs](../src/history.rs) | Historial, revisión pendiente, resultado y recuperación |
| [verify.rs](../src/verify.rs) | Estado de ECS, salud de destinos, GET y hooks |
| [rollout.rs](../src/rollout.rs) | Versión paralela, pesos y promoción |
| [oci.rs](../src/oci.rs) | Paquetes, integridad, ECR y dependencias |

Cuando modifiques la estructura persistida, conserva la lectura de revisiones anteriores y añade una prueba. Si cambias los recursos de ECS, revisa las identidades físicas después de una promoción y el comportamiento al aplicar de nuevo el mismo chart.
