# Informe de validación de v1.0.0

Pruebas locales del 15 de diciembre de 2026 con macOS arm64, Docker Desktop, Floci 2.7.0 y credenciales ficticias. Los [extractos de ejecución](../evidence/) contienen comprobaciones y resultados. Se han omitido rutas locales y datos de sesión.

| Área | Resultado observado |
|---|---|
| [Rust](../evidence/rust.txt) | 11 pruebas unitarias y 16 de CLI correctas. Formato y Clippy sin errores |
| CloudFormation | `cfn-lint` 1.63.0 validó pedidos, tienda dev, tienda prod y el destino sandbox de ejemplo sin llamar a AWS |
| [ECS simulado](../evidence/floci.txt) | Idempotencia, escritura concurrente rechazada, rollback, altas, listener compartido y retirada |
| [Docker con HTTP](../evidence/http.txt) | 15 peticiones iniciales, comprobación de IP, salud y registros. La batería extendida llegó a 19 revisiones |
| [Docker con HTTPS](../evidence/https.txt) | 15 peticiones, validación de cadena y huella de certificado y rechazo de un nombre ajeno antes y después del rollback |
| [Registro OCI](../evidence/ecr.txt) | Publicación y descarga por ECR en Floci con Distribution Registry. Repetición sin escritura y rechazo de digest distinto |
| Composición | Un padre y un subchart desplegable de tres servicios generaron cuatro servicios. Se detectó una modificación local de la dependencia |

## Fallos reproducidos

- Un destino enfermo hizo fallar `test`. El grupo se recuperó al restaurar la ruta de salud.
- Una API que devolvió 503 y una ruta que devolvió 200 de la web provocaron recuperaciones automáticas. Se comprobaron la revisión activa y el vínculo del historial con la fallida.
- El hook previo impidió aplicar la actualización. Otro fallo en el hook posterior produjo una recuperación verificada.
- Una desconexión del cliente de pruebas dejó la operación pendiente. `resume` la confirmó sin reenviar la actualización.
- Una candidata Blue/Green se canceló y otra se promovió. Se probaron un reparto Canary y la vuelta a la versión original después de promover.

## Cómo interpretar las cifras

El reparto del ALB es probabilístico. La prueba configura un 40 % para la candidata y verifica que ambas versiones reciban tráfico entre 80 solicitudes. Los recuentos de la ejecución están en el [registro HTTP](../evidence/http.txt). Los límites, recuentos y cambios de escalado se verifican por las API del emulador a partir de métricas sintéticas de CPU y memoria.

Los contenedores de diagnóstico se ejecutan en Docker y permiten comprobar qué proceso respondió. TLS termina en el ALB de Floci. Quedan fuera las imágenes de negocio, la red y los permisos de una cuenta AWS real, las políticas bajo carga sostenida y los tiempos de recuperación en Fargate. Véase la [lista de validación pendiente](aws.md).
