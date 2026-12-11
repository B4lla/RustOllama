# F15: diario SSH en el catálogo local

`run-remote` y `run-auto` guardan una fila en el catálogo privado y
versionado de la conversación, después de que OpenSSH autentique y
prepare el endpoint pero antes de enviar el prompt. La escritura
recomprueba revisión, modelo y perfil. Mientras el cliente no conoce
el cierre, la fila queda en `outcome_unknown`; no afirma que exista un
worker activo. Si se pierde la respuesta, no hay reenvío. Otro
despacho de ese catálogo al mismo endpoint no lanza hasta resolver
la incertidumbre. No se registra una intención por cada candidato
descartado durante la preparación.

Para guardar un cierre deben coincidir la oferta y el recibo, y la
sesión SSH debe acabar con éxito. Un fallo del proceso no guarda uso
parcial. Un fallo guardando el cierre no devuelve el resultado. No
se guarda prompt, respuesta, huella del prompt, dirección o credencial.
El diario comparte el bloqueo breve de escritura del catálogo, pero no
lo mantiene durante el intercambio SSH. El límite es de 1024 intentos
por catálogo y las páginas tienen hasta 16 entradas; no se borran
intentos automáticamente. El comando de laboratorio sin perfil
`f15-remote-run` no escribe en este diario.

Consulta después de cualquier ejecución, desde el mismo ámbito local:

```sh
ai-daemon subagents "$INSTANCE" "$CHAT" "$CATALOG" remote-status
ai-daemon subagents "$INSTANCE" "$CHAT" "$CATALOG" remote-status --attempt "$ATTEMPT"
ai-daemon subagents "$INSTANCE" "$CHAT" "$CATALOG" remote-status --after "$CURSOR"
```

La consulta es offline, no modifica filas y no reanuda trabajos. El
endpoint conserva su propia plaza; no hay reserva compartida F21,
conciliación autenticada de cierres perdidos ni cancelación remota.
El diario no unifica todavía el historial del coordinador de producto.

Con los binarios y fixture del [procedimiento SSH](f15-remote-gguf-ssh.md)
se amplían estas dos pruebas (no ejecutadas para este cambio):

```sh
python3 scripts/validation/f15_remote_ssh_loopback.py
python3 scripts/validation/f15_auto_ssh_loopback.py
```

No sustituyen la [aceptación entre dos equipos](f15-two-host-acceptance.md).
