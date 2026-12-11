# F09 — carpetas recursivas y referencias de workspace

Extiende workspace-attachments-lab. Walk explícito no recursivo por llamada interna, recorrido acotado por profundidad, directorios, entradas y archivos; sólo metadatos de hijos aprobados, sin lectura automática, omisiones contabilizadas, sin usar como inventario completo. Fallo de límite/I/O no produce resultado parcial. No hay glob, symlink sandbox ni autorización derivada del path.

Target File/Folder/Lines tipado, para salida de parser/selector del host, no interpretación automática de texto del modelo. Resolución sólo entre capturas exactas ya autorizadas: prefijos por segmento, líneas físicas LF con rangos UTF-8/CRLF conservados, orden determinista, límite agregado, solapamientos rechazados, sin truncamiento. Folder representa subconjunto de capturas elegido, no toda la carpeta. Plan no es permiso.

Attach references exige Draft/Reviewed con Reference y todos los originales exactos, lease vigente, journal y ACL, relectura de archivos, revisión/fingerprint de ledger y fence de host. Preparación local de derivados, commit atómico multisource preservando orden de fragmentos, receipts separados por original para retirada exacta. Invalida conteo y undo, no serializa prompt, no exporta ni mide tokens. Los receipts siguen en memoria; falta persistencia y CAS. El host debe presentar spans/plan para revisión antes del efecto, y mantener fence de workspace/autoridad durante toda la operación. No se conecta aún parser F08 ni UI nativa, no se duplican sus gramáticas.

## Validación diferida

```sh
cargo test -p ai-context-engine --features workspace-attachments-lab --test workspace_attachments
cargo test -p ai-context-engine --all-features
```

Cuatro pruebas nuevas escritas, no ejecutadas; recorrido real, resolución de líneas y presupuesto, attach multisource y rollback ante cambios.
