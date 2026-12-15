# Validación en una cuenta AWS de pruebas

**Estado de v1.0.0.** La validación ejecutada fue local. Este documento prepara un ensayo posterior con una cuenta de pruebas. Ningún comando de la sección de validación local consulta una cuenta AWS.

## Preparación sin conexión

Desde la raíz, ejecuta el ensayo con datos ficticios. El script usa `lint`, `template` y `upgrade --atomic --dry-run`. Comprueba que coinciden las plantillas y ejecuta `cfn-lint` si está instalado.

```bash
bash tests/aws-offline.sh
```

Prepara copias locales de [kramecs.example.yaml](../examples/aws-sandbox/kramecs.example.yaml) y [values.example.yaml](../examples/aws-sandbox/values.example.yaml). Los archivos con extensión `.local.yaml` quedan excluidos de Git. Antes de usar una cuenta sustituye todos los identificadores, las imágenes y los nombres del ejemplo.

```bash
bash tests/aws-offline.sh destino.local.yaml valores.local.yaml
```

El script de ejemplo espera el entorno `sandbox`, tres servicios y un ALB propio con HTTPS en eu-west-1. Ajusta las aserciones y la región si cambias la arquitectura.

## Recursos y permisos que confirmar

- Cuenta, perfil, región, presupuesto, tiempo máximo de ejecución y responsable de retirar el entorno. Utiliza recursos exclusivos de pruebas.
- Clúster ECS, roles de ejecución y aplicación, repositorios ECR privados de la región y un bucket S3 privado con versionado. Las imágenes deben existir y servir las rutas del ejemplo o las que hayas configurado.
- ALB interno, certificado ACM emitido y válido para los hosts de las pruebas. Comprueba subredes de distintas zonas, grupos de seguridad, acceso a las imágenes y logs, y conectividad del ejecutor de `test` con el listener.
- El principal de despliegue necesita las operaciones de CloudFormation, recursos del stack, paso de roles, lectura de ECS y ELBv2, consulta de ECR y acceso al prefijo de estado. Para distribuir charts revisa además las operaciones de capas y manifiestos de ECR. El alcance exacto depende de los recursos y de los roles vinculados al servicio disponibles.
- Para un listener compartido reserva las prioridades del chart y dos adicionales para pruebas progresivas. Limita quién puede enviar las cabeceras de previsualización.

## Ensayo remoto pendiente

Los siguientes ejemplos realizan llamadas reales y pueden generar costes. Ejecútalos únicamente dentro del ensayo AWS autorizado. La primera fase comprueba la identidad y calcula las diferencias. Revisa las salidas antes de crear recursos.

```bash
kramecs_sandbox() {
  ./bin/kramecs -C examples/tienda --config destino.local.yaml --env sandbox "$@"
}
kramecs_sandbox diff tienda-sandbox -f valores.local.yaml
```

Una vez acordado el ensayo, estas órdenes crean la release y verifican servicios, rutas y certificados.

```bash
kramecs_sandbox install tienda-sandbox -f valores.local.yaml
kramecs_sandbox status tienda-sandbox
kramecs_sandbox test tienda-sandbox
kramecs_sandbox history tienda-sandbox
```

Registra la revisión de base y los digests. Ensaya una nueva versión con `upgrade --atomic`, luego una comprobación que falle de forma controlada. Comprueba en el historial el intento fallido y la recuperación, y repite `test`. Valida la vía Blue/Green o Canary siguiendo la [guía de despliegues](despliegues.md). Una prueba de carga acotada debe verificar métricas reales, escalado y vuelta a la capacidad de reposo.

## Cierre

Comprueba la cuenta y la release antes de la retirada planificada.

```bash
kramecs_sandbox uninstall tienda-sandbox --yes
kramecs_sandbox status tienda-sandbox
kramecs_sandbox history tienda-sandbox
```

El historial y sus versiones de S3, los grupos de logs retenidos, las imágenes, los charts y la infraestructura preexistente requieren su propia política de conservación. Revisa el inventario final y los costes. Conserva los resultados sin secretos.
