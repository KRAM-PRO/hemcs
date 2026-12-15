# Roadmap de kramecs

El desarrollo de los hitos 0.3 a 1.0 se publica junto en **v1.0.0**. Los números intermedios identifican etapas del proyecto. La validación se ha limitado a Floci, Docker y comprobaciones locales.

| Hito | Entrega | Estado |
|---|---|---|
| 0.1 | CLI Rust, YAML y Jinja, destinos, historial S3, rollback | Completado |
| 0.2 | Varios servicios, ALB propio o compartido, CPU y memoria, pruebas HTTP y HTTPS | Completado |
| 0.3 | `test`, comprobación de salud y `upgrade --atomic` con recuperación verificada | Completado |
| 0.4 | Blue/Green, Canary por pesos, promoción, cancelación y retorno a la base | Completado |
| 0.5 | Empaquetado reproducible, publicación y descarga de charts OCI en ECR | Completado |
| 0.6 | Dependencias locales y OCI, valores por subchart y hooks declarativos | Completado |
| 1.0 | Estabilización local, pruebas de interrupción, integridad, documentación y binario para macOS arm64 | Completado |
| Validación AWS | Cuenta de pruebas, red, IAM, imágenes reales y pruebas de carga | Preparada, sin ejecutar |

## Siguiente decisión

Antes de adoptar la herramienta en producción, ejecutar el [ensayo de AWS](docs/aws.md) en una cuenta de pruebas autorizada y medir cuánto tarda la recuperación con aplicaciones reales. Guardar evidencia de los permisos mínimos, la disponibilidad durante la promoción, los fallos de salud y el coste del entorno.

## Alcance actual

Los [resultados](docs/validacion.md) distinguen el tráfico real en Docker, las métricas simuladas de CloudWatch y las verificaciones sin conexión. La progresión del tráfico es manual. Los hooks son GET y el primer registro de distribución admitido es ECR privado. La versión del chart y la de la CLI tienen ciclos independientes.
