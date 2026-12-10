# ADR-102 — F16: consumidor desktop compartido Windows/Linux

Estado: laboratorio opt-in. Extrae diario fijo scheduler-notice.sqlite3, formato agregado, init/status/drain/resolve y nueva página de receipts a desktop_notice, reutilizado por ambos OS y por serve-local. Se conserva formato y ruta ADR-101 (Windows); Linux crea fichero 0600. No usar simultáneamente consumidor ai-daemon-notice-lab ADR-091 de journal externo: ese consumidor no comparte lock; no migración ni detección automática de otro journal. Cada instalación comienza en head actual, no reenvía historial. Anchors de generación, lock cooperante y CAS de intención no autentican origen físico ni demuestran visualización.

LinuxSink requiere /usr/bin/notify-send canónico root-owned no escribible por otros, hash SHA-256 explícito, UID no root y real/efectivo/saved/fs idénticos según /proc/self/status, /run/user/UID privado y socket bus propio, sin bus de entorno ni shell. Cada envío revalida identidad/helper/bus. Sólo contadores y texto fijo; éxito de helper = Accepted, no confirmación del usuario. Error posterior a spawn Unknown, timeout con kill/wait acotado y sin retry. Dependencia del paquete notify-send del host y escritorio D-Bus interactivo. Sin llamada real ni garantía de sandbox/TOCTOU.

Config opcional Linux en serve-local: `"linux_notice":{"notify_send_sha256":"<64 hex>"}`; Windows conserva windows_notice. Config SHA cubre elección. Journal debe inicializarse explícitamente con notice-init. Se drena al inicio y tras Completed/NeedsReview/Idle; stop ante límite/error/Unknown. CLI notice-receipts AFTER|- THROUGH LIMIT muestra metadata sin contenido. Corrección estática de import sqlx::Connection para close() y de tipos de join_paths Windows. No cambio de esquema, dependencia o producto; Cargo.lock devuelve 404 en esta rama, no se inventa ni se acredita compilación.

Pruebas escritas: agregación compartida y UID inválido (Linux), más test fijo de script Windows preexistente. No ejecutadas.
- cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe
- cargo run -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe -- --help

Notificaciones locales automáticas Windows/Linux implementadas en código de laboratorio. No se marca objetivo general hasta provisión de AUMID Windows, integración de producto, exclusividad de fuentes y prueba física. Sin instalación, toast ni D-Bus ejecutados.
