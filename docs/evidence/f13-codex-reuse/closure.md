# F13 — retención supervisada de proceso Codex


F13 Codex-only reuse: Process::park_pinned consume Transport tras terminal/proof/idle y commit Book::checkpoint; conserva únicamente sesión RPC y mapping checkpoint, no approvals, cuotas, history cache ni proof. Process::reuse_pinned exige Admission::Reuse exacta, revisión host nueva de identidad/config/idle/efectos, checkpoint y misma conexión/worker; reabre dispatcher con IDs RPC y seen turns monotónicos, fuerza resume tipado y lectura fresca de historial. Error en checkpoint/reuse cerca worker exacto; sin rotación ni multiplexing. Cuatro tests escritos, no ejecutados. Sin deps/migraciones nuevas; no persistencia durable, integración host/daemon ni prueba física. Claude queda fuera de este bloque. Ver docs/evidence/f13-codex-reuse/closure.md.

El host debe serializar el único propietario de Process y garantizar observaciones independientes de idle, ausencia de callbacks/efectos pendientes y configuración efectiva. No se infiere idle por ausencia de bytes. El proceso retenido pertenece al mismo hilo/cuenta; no se reutiliza para otras conversaciones. El estado del protocolo no reinicia IDs y el transport por run no conserva permisos. Se requiere Book::admit explícito y nueva revisión, no se emite prompt de forma automática. Una revisión de reuse inválida con lease exacto admitido pone en cuarentena el worker; el host debe detener y reconciliar. El checkpoint sigue in-memory y no es una transacción durable. Los mensajes tardíos no reconocidos siguen fail-closed. No se ha modificado Claude, ni ejecutado proveedor o pruebas.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```
