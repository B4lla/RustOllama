# F15: ciclo físico de un worker local de solo lectura

En Linux, el adaptador de laboratorio conecta una reserva admitida del
`Coordinator` con un proceso hijo del propio `ai-daemon`. Usa un perfil
de diagnóstico explícito, sin modelo, que mide bytes y líneas de una
instantánea de texto UTF-8. No invoca shell, archivos del workspace, red,
proveedores ni herramientas. La ruta absoluta al binario, el reloj del
padre, la revisión y los bytes son entradas del host de confianza; ni la
propuesta ni el token de reserva conceden acceso a datos.

## Contrato del host

1. Crear la reserva exacta para la ruta local CPU de diagnóstico y pasar
   únicamente los bytes previamente autorizados; para este perfil la
   revisión es el SHA-256 de esos bytes, no un manifiesto de producto.
2. `delegation_worker::start` vuelve a verificar admisión y plazo y publica
   la intención antes de crear el proceso. No ejecuta rutas remotas,
   GPU, herramientas ni perfiles de escritura. Entrada máxima de 256 KiB,
   salida máxima de 512 bytes. No hay reintento automático.
3. `Running::finish` envía los bytes por stdin, aplica el menor plazo entre
   la reserva y el límite de diez segundos y observa la cancelación del
   host. Solo el proceso hijo directo se puede terminar. No confirma el
   cierre hasta recoger su estado; si no puede hacerlo conserva la
   incertidumbre. Soltar el handle solicita terminar, pero no equivale a
   confirmar el cierre.
4. Si el proceso termina correctamente, verificar métricas y digest
   contra los bytes originales y dejar el resultado pendiente de revisión.
   Cancelar o vencer descarta la salida. No hay inyección de contexto ni
   aplicación de cambios. El host debe revisar explícitamente antes de
   agregar y guardar el historial, que no contiene los bytes inspeccionados.

Si el supervisor falla, la intención permanece pendiente sin reinicio
automático. Aún no hay conciliación física tras reinicio ni reserva F21
entre catálogos. El protocolo es privado de laboratorio, no una API
privilegiada ni un sandbox de código arbitrario. No valida inferencia
GGUF, permisos vivos de producto, ejecución remota, Windows ni UI.

## Verificación

Linux, Rust 1.85.1. En la rama histórica sin lockfile se generó uno local
antes de probar; no se versiona.

```sh
cargo generate-lockfile --offline
cargo test --locked --offline -p ai-agent-core
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo build --locked --offline -p ai-daemon
```

Pasaron 88 pruebas de núcleo y 23 de daemon (una auxiliar incluida y
otra omitida por la suite). Las integraciones arrancan el binario real,
verifican revisión y archivo desde otro proceso, cancelación, caducidad,
rechazo de duplicados y de rutas ajenas, y el fallo de arranque sin
reintento. La suite del binario del daemon conserva nueve fallos que se
reprodujeron sin cambios en `b860e5d`: siete por ausencia del reactor
Tokio y dos por restricción de IPC del entorno. Clippy estricto de la
rama falla por avisos heredados; la comprobación enfocada pasa al
exceptuar `too_many_arguments`, `type_complexity` y `manual_range_patterns`.
