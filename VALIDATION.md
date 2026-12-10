# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F05/F04a terminal streaming: 9 pruebas ordinarias nuevas y 1 smoke PTY ignorado por defecto (más fixture), escritas no ejecutadas. portable-pty =0.9.0 opcional; lockfile/MSRV/licencias y OS pendientes. No sandbox, árbol, emulador, IPC ni integración de agente. Ver `docs/evidence/f05-terminal-streaming/closure.md`.


## F05 — PTY nativa y recibo de cierre

Rust 1.85.1 con Cargo.lock versionado en la rama, portable-pty 0.9.0
opt-in. En Linux se ejecutaron los dos smokes PTY reales: interacción,
resize aceptado y salida final preservada; cierre de un hijo activo y
unión del reader. Con canario sintético no heredado. Se prueban además
presupuesto de cierre, recibo pendiente y resultado estable. El workflow
F05 valida Linux y Windows por separado. Sin árbol completo, aislamiento
OS, rendimiento en el equipo del usuario ni integración del workbench.

## F05 — Controlador manual para interfaz

Rust 1.85.1 / Linux, lockfile intacto: terminal y broker sin feature
(50 tests) y con `ai-terminal/pty-lab` (61 tests), 5 smokes PTY reales,
Clippy estricto y build de ai-terminal opt-in. Los 3 smokes del controlador
verifican recepción de entrada, resize y salida final, cierre al soltar
el dueño y que dos sesiones activas no se afectan. Los contratos cubren
cola llena, controles descartados, apertura denegada o modificada,
cierre antes de abrir y espera del arranque. El workflow F05 repite
los contratos y smokes con Windows y Ubuntu.
Sin UI, hardware del usuario, cancelación de I/O en curso, aislamiento
ni terminación de árboles. Comandos en [terminal-lab](docs/terminal-lab.md).

## F05 — Celdas ANSI de sólo lectura

Rust 1.85.1 / Linux: modo base, `pty-lab`, `vt-lab`, Clippy estricto y
build del crate. Cinco contratos nuevos de visualización: continuidad
de UTF-8/SGR, pausa oculta y pérdida, scrollback y pantalla alternativa,
controles de host inertes y geometría. El smoke opt-in usa una PTY
real y verifica un token rojo y la salida final del hijo. El árbol
Cargo de `vt-lab` usa vte sin `std`, con almacenamiento OSC acotado.
Cargo.lock sólo añade vt100, vte, unicode-width y arrayvec, sin
actualizar dependencias existentes. Véase [terminal-lab](docs/terminal-lab.md)
para los comandos; no se certifica el panel ni el aislamiento.

## F05 — Cierre de la sesión Linux

Rust 1.85.1 / Linux, feature `linux-session-lab`: se verifica que una
revisión del modo directo no autoriza el modo de sesión. Dos smokes
abren una PTY real y dejan un hijo y un nieto en grupos de procesos
distintos. Tanto al cerrar manualmente como al salir el líder por su
cuenta, los pidfds de ambos descendientes indican salida; el proceso
de control de otra sesión queda vivo. Sin dependencia nueva en el
lockfile: se reutiliza el rustix ya fijado. El workflow conserva las
regresiones de Windows y Ubuntu y añade los dos smokes de sesión en
Linux. No se declaran cubiertos procesos fuera de sesión, todo el
árbol, un Job Object de Windows ni aislamiento del sistema.

### Regresión Linux con SID 0

Ubuntu CI mostró que el inventario podía recibir un SID sin pertenencia
de usuario. El laboratorio lee ahora el campo de sesión en
[`/proc/PID/stat`](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html)
sin convertir cero en un PID positivo. Hay pruebas de SID cero, nombre
con paréntesis y bytes no UTF-8 y rechazo de registros truncados/inválidos.
No se amplía el conjunto de procesos elegibles para una señal.
