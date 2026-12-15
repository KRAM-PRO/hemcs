# kramecs

**Despliega varios servicios en Amazon ECS Fargate con un chart YAML y un binario Rust.** Cada release agrupa sus servicios en un stack de CloudFormation y guarda revisiones en S3. Puedes probar las rutas del ALB, desplegar una candidata en paralelo y volver a la versión anterior.

[Descargar v1.0.0](https://github.com/KRAM-PRO/hemcs/releases/tag/v1.0.0) · [Guía de uso](docs/guia.md) · [Despliegues](docs/despliegues.md) · [Pruebas](docs/desarrollo.md) · [Cambios](CHANGELOG.md)

> La versión 1.0.0 se validó localmente con Floci y Docker. La [validación en una cuenta AWS](docs/aws.md) queda pendiente. Los destinos del repositorio contienen identificadores ficticios.

## Empezar sin credenciales

Descarga `kramecs-1.0.0-macos-arm64.zip` y `SHA256SUMS` de la release para macOS con Apple Silicon. Desde la carpeta de descarga, comprueba el checksum y abre el proyecto.

```bash
shasum -a 256 -c SHA256SUMS
unzip kramecs-1.0.0-macos-arm64.zip
cd kramecs
./bin/kramecs --version
./bin/kramecs -C examples/tienda lint
./bin/kramecs -C examples/tienda template --manifest
./bin/kramecs -C examples/tienda deploy tienda --dry-run
```

Si has clonado `KRAM-PRO/hemcs`, compila el binario desde la raíz con Rust estable y las herramientas de compilación de tu plataforma. El repositorio incluye `Cargo.lock`. La CLI no requiere Helm, Kubernetes, AWS CLI ni Python.

```bash
cargo build --locked --release
mkdir -p bin
cp target/release/kramecs bin/kramecs
./bin/kramecs create mi-tienda --multi
./bin/kramecs -C mi-tienda lint
```

## Qué contiene el chart

| Servicio | Ruta inicial | Capacidad |
|---|---|---|
| API | `/api/*` | 1–4 tareas, CPU objetivo del 60 % |
| Web | `/*` | 1–3 tareas, memoria objetivo del 75 % |
| Worker | Sin ruta | Una tarea |

Modifica [values.yaml](examples/tienda/values.yaml) y añade las diferencias por entorno en [values-prod.yaml](examples/tienda/values-prod.yaml). [MiniJinja](examples/tienda/templates/services.yaml) genera un manifiesto por servicio. El ejemplo usa [un ALB interno o un listener existente](examples/tienda/kramecs.yaml). La ruta exacta `/api` cae en la web. `/api/` y los recursos bajo ella llegan a la API.

## Flujo de trabajo

| Necesidad | Comandos |
|---|---|
| Crear y revisar | `create`, `lint`, `template`, `plan` o `diff` |
| Gestionar una release | `install`, `upgrade --atomic`, `deploy`, `uninstall --yes` |
| Verificar y recuperar | `test`, `status`, `history`, `get`, `resume`, `rollback` |
| Blue/Green o Canary | `stage`, `traffic`, `promote`, `abort` |
| Distribuir charts | `package`, `push`, `pull`, `dependency build` |

Para probar un despliegue completo en local, consulta los [requisitos de Floci y Docker](docs/desarrollo.md). La prueba extendida instala su propio entorno, provoca fallos controlados y limpia los recursos al terminar.

```bash
KRAMECS_EXTENDED=1 bash tests/floci-http.sh
bash tests/floci-http.sh --https
bash tests/floci-registry.sh
```

## Documentación

- [Guía completa de charts, entornos, ALB, escalado e historial](docs/guia.md)
- [Pruebas de aplicación, hooks, recuperación y tráfico progresivo](docs/despliegues.md)
- [Empaquetado OCI, ECR y dependencias](docs/charts.md)
- [Desarrollo, pruebas locales y organización del código](docs/desarrollo.md)
- [Preparación de un entorno AWS de pruebas](docs/aws.md)
- [Resultados verificables de la release](docs/validacion.md)
- [Hitos y límites de la versión](ROADMAP.md)
