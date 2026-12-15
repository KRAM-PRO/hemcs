# Verificación y despliegues progresivos

Los ejemplos usan una release `tienda` ya instalada. Ejecuta las órdenes desde un chart con su `kramecs.yaml` o añade `-C ruta/al/chart`. Para experimentar sin AWS, ejecuta la [prueba extendida](desarrollo.md).

## Comprobar la revisión activa

```bash
kramecs test tienda --env dev
kramecs status tienda
kramecs history tienda
```

`test` lee el historial de S3 y contrasta la revisión con CloudFormation. Utiliza los manifiestos guardados y comprueba la definición de tarea, las tareas pendientes, el estado del servicio y la capacidad deseada. En servicios con rutas comprueba los destinos de ELBv2 y ejecuta los GET declarados. Los workers sin ruta se comprueban en ECS.

La orden imprime un informe YAML y termina con un código distinto de cero si falla una comprobación. Espera como máximo 15 segundos a que los destinos estén sanos. `--timeout 0` pide una lectura inmediata. En el informe se excluyen los destinos en retirada. Un servicio escalado a cero sin pruebas GET puede tener el grupo vacío.

En el chart de tienda, añade las siguientes claves a los valores de la API. Ajusta la ruta y el patrón a tu aplicación.

```yaml
services:
  api:
    checks:
      - path: /api/health
        status: 200
        contains: '"service":"api"'
        timeoutSeconds: 5
    hooks:
      preUpgrade:
        - path: /api/health
      postUpgrade:
        - path: /api/health
          contains: '"service":"api"'
      postRollback:
        - path: /api/health
```

En un chart propio estos campos pertenecen a `spec` de cada `Service`. Si el cuerpo se serializa con espacios distintos, cambia el texto de `contains`. La búsqueda es literal en el primer MiB de la respuesta. Los códigos de redirección se observan sin seguirlos. El estado esperado por defecto es 200 y cada GET dispone de cinco segundos, configurables entre 1 y 60.

El destino es el ALB de la release. El dominio procede de `ingress.host` o del DNS del balanceador. Para un comodín indica en cada prueba el `host` concreto. El cliente debe poder llegar al ALB y confiar en el certificado. No incluyas contraseñas ni tokens en las rutas. Las pruebas deben ser de lectura y tolerar repeticiones.

## Hooks

Son comprobaciones HTTP declarativas. No ejecutan scripts ni migraciones.

| Hook | Cuándo se ejecuta | Efecto de un fallo HTTP |
|---|---|---|
| `preUpgrade` | Antes de reservar una actualización con cambios, contra la release instalada | Impide la actualización |
| `postInstall` | Al terminar una instalación | Informa del fallo y deja la instalación disponible para inspección |
| `postUpgrade` | Tras aplicar una actualización, incluidas las transiciones progresivas | Con `--atomic` inicia recuperación |
| `postRollback` | Tras aplicar una revisión anterior | Informa del fallo o mantiene pendiente una recuperación automática |
| `preUninstall` | Antes de borrar el stack | Impide el borrado |

Una operación sin cambios no crea revisión ni ejecuta los hooks. Si falla un hook posterior en una operación sin recuperación automática, la CLI devuelve error y guarda el motivo en la revisión desplegada. Un error de transporte deja pendiente la comprobación posterior. Consulta `status` antes de usar `resume`.

## Recuperar una actualización fallida

```bash
kramecs diff tienda -f siguiente.yaml
kramecs upgrade tienda -f siguiente.yaml --atomic --timeout 300
kramecs history tienda
```

`--atomic` requiere una revisión activa. Tras el éxito de CloudFormation y ECS se verifican los destinos y las pruebas de la nueva versión. Un fallo observado, por ejemplo un 503 o una respuesta sin el contenido esperado, registra el intento fallido y reserva la recuperación mediante una misma escritura condicional en S3. La CLI restaura el último snapshot activo como nueva revisión y vuelve a comprobarlo. Si la recuperación es correcta, `recovered: true` aparece en la salida. El comando original devuelve error para que CI detecte que la actualización falló.

El tiempo de espera del stack y el de los destinos se aplican por fase. Una recuperación dispone de otra ventana. Un error de conexión, una respuesta incierta de AWS o una interrupción puede dejar la revisión pendiente.

```bash
kramecs status tienda
kramecs resume tienda
```

`resume` comprueba el resultado sin reenviar la operación. Si la verificación de una restauración automática sigue fallando, corrige el problema de disponibilidad antes de reanudarla. Reserva `resume --retry` para una solicitud que no llegó a aplicarse. Nunca descartes una operación mientras siga en curso. El rollback cubre la configuración del stack y deja fuera migraciones, datos y cambios de secretos.

## Blue/Green

La release debe estar estable. Elige un servicio con ALB y prepara un archivo de valores que cambie únicamente ese servicio. Incluye los valores utilizados en la instalación cuando provengan de `-f` o de opciones de la consola.

```bash
kramecs stage tienda --service api --strategy blue-green --priority 1 -f siguiente.yaml
kramecs test tienda
kramecs promote tienda
```

`stage` crea una segunda tarea definida en ECS, un servicio y un grupo de destino separados. El tráfico ordinario sigue en la versión estable. `promote` comprueba la candidata, mueve la ruta a su grupo y retira el servicio anterior. La nueva versión conserva el nombre lógico `api` y puede cambiar de nombre físico. Para cancelar antes de promover usa `kramecs abort tienda`. Después de promover usa `rollback` con la revisión de base.

## Canary

```bash
kramecs stage tienda --service api --strategy canary --priority 1 -f siguiente.yaml
kramecs traffic tienda 10
kramecs status tienda
kramecs traffic tienda 40
kramecs promote tienda
```

El peso de la candidata admite valores de 0 a 99. `traffic tienda 0` retira el tráfico normal de la candidata sin destruirla. `promote` completa el cambio. El peso es una proporción estadística y la progresión es manual. Las órdenes `stage`, `traffic` y `promote` activan la verificación y recuperación por defecto. Un fallo recupera la revisión inmediatamente anterior, que puede contener un reparto parcial. `abort` vuelve a la revisión anterior a `stage`.

### Condiciones operativas

- Se admite una candidata por release. Durante la transición conserva la misma configuración de destino, host, path y prioridad de la ruta principal. El nombre `kramecs-preview` se reserva para la candidata. Evita usar el sufijo `-slot-b` en otro servicio con el mismo prefijo.
- `--priority 1` reserva las prioridades 1 y 2 para probar ambas versiones. Ambas deben preceder a la ruta principal y estar libres en el listener. En listeners compartidos comprueba también las reglas ajenas al chart.
- Las cabeceras `X-Kramecs-Preview: candidate` y `X-Kramecs-Preview: stable` permiten seleccionar cada versión. **Cualquier cliente con acceso al listener puede enviarlas.** Usa el mecanismo en una red controlada o filtra las cabeceras en el punto de entrada público.
- Ambas versiones consumen capacidad mientras estén activas. La promoción y la cancelación son operaciones de CloudFormation que pueden tardar. No se garantiza ausencia de interrupciones en AWS hasta validarlo en el entorno de destino.
- `stage --dry-run` consulta el estado y resuelve imágenes. `template` es una vista local del chart sin el estado de los servicios promovidos. Usa `diff` o `get` cuando necesites contrastar el estado persistido.
