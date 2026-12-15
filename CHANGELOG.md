# Cambios

## 1.0.0 · 15 de diciembre de 2026

Primera entrega en GitHub. Integra los hitos desarrollados desde la versión 0.2.0.

- **Verificación.** `test` comprueba la revisión activa, las tareas de ECS, la salud de ELBv2 y las respuestas GET declaradas en YAML. Incluye validación TLS y condiciones de estado y contenido.
- **Recuperación.** `upgrade --atomic` registra el intento fallido, guarda una revisión de recuperación y vuelve a comprobarla. Los errores de transporte conservan la operación pendiente para `resume`.
- **Tráfico progresivo.** `stage`, `traffic`, `promote` y `abort` gestionan una candidata por release. Se admiten Blue/Green y Canary con grupos de destino independientes.
- **Distribución.** `package`, `push`, `pull` y `dependency build` permiten publicar en ECR privado, fijar el digest OCI y combinar charts.
- **Hooks.** Comprobaciones antes y después de actualizar, después de instalar o restaurar, y antes de desinstalar.
- **Código Rust.** El compilador prohíbe `unsafe_code` en todos los objetivos propios. La implementación YAML usa `serde-saphyr`.
- **Validación.** La release incluye pruebas reproducibles para Floci, Docker y una preparación local del ensayo AWS. No se han desplegado recursos en AWS real.

### Migrar desde 0.2

Los charts mantienen `kramecs.io/v1alpha1`. Los campos nuevos son opcionales. Se conservan las rutas del historial S3 y la lectura de snapshots anteriores. Evita mezclar versiones de la CLI al escribir el mismo historial porque clientes antiguos pueden rechazar campos nuevos. Antes de actualizar, revisa `diff` y conserva el versionado de S3. Las plantillas deben emitir YAML válido y usar tipos explícitos en valores ambiguos.

## 0.2.0

Varios servicios por release, listener compartido o propio, rutas por host y path, escalado por CPU o memoria, y pruebas de enrutamiento real en Docker con Floci.

## 0.1.0

CLI autónoma para ECS Fargate con YAML, MiniJinja, CloudFormation, historial en S3 y rollback.
