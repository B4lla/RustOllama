# ADR-093 — F03: recorrido operativo de archivos generales y cuotas

Estado: implementación del laboratorio local, no integración de producto.

El CAS general ya admite referencias exact-scope, SHA-256, deduplicación verificada, cuotas de blob/biblioteca, margen libre, reservas lógicas y crédito de cola. Se añade API de revisión de fichero externo, admisión confirmada con hash de revisión, lectura/exportación verificada a un nuevo archivo privado externo, inspección de inventario y cuota de pico incluyendo staging, reservas y cola. La importación vuelve a verificar bytes en el put existente; el export verifica también la copia y publica sin sobrescribir. Se rechazan links, rutas internas y scopes ajenos. El límite de confianza sigue siendo directorio privado y escritores cooperantes; no autenticación, ACL Windows ni protección contra TOCTOU hostil. No se asigna capacidad física ni se activa ningún modelo. La cuota no es una reserva.

Nuevo binario opt-in shared-cas-probe (init, inventory, quota, preview, import, export, list). Reutiliza dependencias del workspace. No modifica esquema v10 ni F01. Cuatro pruebas Rust escritas (una Unix-only), no ejecutadas.

Validación pendiente:
- cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_files --test store
- cargo run --locked -p ai-model-store --features shared-cas-cli --bin shared-cas-probe -- --help

Criterios de desarrollo de la PR: almacenar por hash, deduplicar y gestionar cuotas lógicas locales disponen de recorrido API/CLI; creación de backup cifrado ya dispone de API y comando daemon opt-in ADR-079–084. Checks de esos objetivos se refieren al código de laboratorio local; no significan validación o integración de producto. Restauración de backups, GC de producto, red, scheduler de producto, reserva física, autenticación, UI, lockfile y ejecución quedan separados y abiertos.
