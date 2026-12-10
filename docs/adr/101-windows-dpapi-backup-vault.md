# ADR-101: Almacén local de claves de copia en Windows

**Estado:** adaptador offline Windows de laboratorio independiente de SQLite.
No se integra en el arranque, la UI ni la programación de copias reales.

Windows protege cada generación con DPAPI de **usuario actual**, no de máquina,
mediante `ProtectedData` de .NET Framework. El llamador de confianza aporta
la raíz de Windows y un directorio dedicado privado. El adaptador solo puede
invocar el Windows PowerShell del sistema con dos operaciones fijas, sin
perfil ni entrada interactiva. No acepta comandos, no busca ejecutables en
PATH, no transmite claves por argumentos o variables, y no registra la salida.
Solo intercambia bytes acotados por tuberías privadas. Un perfil de usuario no
disponible, una política que impida esta operación o un fallo de DPAPI detienen
el flujo. No se intenta cifrado alternativo ni ámbito de máquina.

En disco solo se guardan registros envueltos por DPAPI. Cada clave se publica
tras verificar que DPAPI recupera el registro exacto. Se comprueba de nuevo la
generación esperada bajo el lease y se publica un nuevo archivo sin reemplazar
los anteriores, tras sincronizar su contenido. El nombre contiene generación
e ID opaco, cotejados con el interior protegido antes de usar una clave. Se
rechazan nombres inesperados, huecos, identificadores repetidos, reparse points
en archivos y registros no verificables. El límite de 64 generaciones bloquea
nuevas rotaciones en lugar de borrar claves. Una publicación incierta requiere
observar el almacén; no se reintenta a ciegas.

El caller debe proporcionar un directorio local con ACL apropiada: el
adaptador no establece ni certifica la ACL de Windows o todos sus ancestros. No
impide rollback por reemplazo del directorio o eliminación de todo el sufijo,
no protege contra ejecución hostil bajo la misma cuenta y no acredita
durabilidad del directorio tras corte eléctrico ni recuperación en otro equipo.
No autoelimina temporales de una ejecución caída. La recuperación de cuenta o
migración de claves, instalación/autorización de producto y el flujo real de
copias/restauración permanecen abiertos. Linux no usa este adaptador.

## Reproducción

```sh
cargo test --locked -p ai-persistence --lib backup_vault_disk
cargo test --locked -p ai-persistence --test backup_vault --test backup_vault_windows
```

Los tests de journal usan un protector de prueba en Linux. El test Windows usa
DPAPI real en la identidad del runner, reabre el almacén y restaura la copia
anterior a rotar. No implica que el entorno del usuario esté validado.

Documentación: [Microsoft ProtectedData](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.protecteddata)
y [Microsoft CryptProtectData](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata).
