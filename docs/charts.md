# Charts OCI y dependencias

## Empaquetar sin red

```bash
./bin/kramecs -C examples/tienda package -d dist
```

Genera `dist/tienda-0.2.0.tgz`. La versión del chart se toma de `Chart.yaml` y puede diferir de la versión de la CLI. El informe YAML muestra `layerDigest` para el archivo y `digest` para el manifiesto OCI completo. Usa el segundo para fijar una dependencia. Si ya hay un archivo con ese nombre, el comando se detiene.

Se incluyen `Chart.yaml`, `values.yaml`, valores por entorno, plantillas YAML y los subcharts declarados. Quedan fuera `kramecs.yaml`, `*.local.yaml`, `.env` y los binarios. Revisa los valores antes de publicar, especialmente si contienen variables en texto claro. Los límites son 512 archivos regulares, 8 MiB de contenido y ocho niveles de dependencias.

## Publicar y descargar

Usa un repositorio ECR existente en la cuenta y región del destino. El último segmento debe coincidir con el nombre del chart. Configura etiquetas inmutables en ECR para que el registro también rechace sustituciones concurrentes.

El siguiente ejemplo apunta al entorno local `dev` de tienda. Requiere un Floci activo en el puerto indicado, Docker para su registro y el repositorio ficticio `charts/tienda` ya creado. Para ejecutar todo el flujo en un entorno temporal utiliza `bash tests/floci-registry.sh`.

```bash
repo=oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/charts/tienda
./bin/kramecs -C examples/tienda push "$repo"
./bin/kramecs -C examples/tienda pull "$repo" --version 0.2.0 -d checkout
./bin/kramecs -C checkout/tienda --config examples/tienda/kramecs.yaml lint
```

`push` construye el paquete desde el directorio, escribe sus capas con la API de ECR y registra el manifiesto. Repetir el envío con el mismo tag y digest devuelve `pushed: false`. Una versión ocupada con otro digest se rechaza. Los metadatos de compilación SemVer se representan con `_` en la etiqueta.

`pull` verifica el manifiesto, el tamaño, el SHA-256 de la capa, los nombres de archivo y la identidad del chart antes de entregar el directorio. Puedes fijar el digest del manifiesto con `--digest sha256:…`. El directorio final debe ser nuevo. Proporciona un archivo de destino local con `--config` tras la descarga.

El formato OCI contiene una configuración `application/vnd.kramecs.chart.config.v1+json` y una capa `application/vnd.kramecs.chart.content.v1.tar+gzip`. Son artefactos de kramecs y requieren su motor de plantillas. El cliente actual admite ECR privado en la partición comercial de AWS y la emulación de ECR en Floci.

## Componer charts

Para una dependencia local, coloca el subchart en `charts/tienda` y añade a `Chart.yaml` del padre lo siguiente.

```yaml
dependencies:
  - name: tienda
    version: 0.2.0
```

Para descargarla desde ECR, añade el repositorio y el digest completo e inmutable devuelto por `push`. El marcador del siguiente fragmento debe sustituirse antes de usarlo.

```yaml
dependencies:
  - name: tienda
    version: 0.2.0
    repository: oci://000000000000.dkr.ecr.us-east-1.amazonaws.com/charts/tienda
    digest: "sha256:<64 dígitos hexadecimales del manifiesto>"
```

Ejecuta `kramecs dependency build` desde el chart padre. Descarga las dependencias directas que falten y comprueba las presentes. Las transitivas se incluyen en el paquete del hijo. Para cambiar una dependencia conserva una copia de la versión anterior y deja libre su directorio antes de descargar la nueva. `lint` y `template` trabajan con las dependencias ya disponibles en disco.

Los valores del padre pueden cambiar la configuración de cada dependencia.

```yaml
dependencies:
  tienda:
    services:
      worker:
        replicas: 3
```

El hijo combina sus valores por defecto, su archivo de entorno y las modificaciones del padre. Cada componente comparte el destino, la release, el listener y el ciclo de rollback. Los nombres de servicio y prioridades deben ser únicos en el conjunto. Dos subcharts que solo usen `{{ release }}` como nombre producirán una colisión. Dales nombres estables y distintos.
