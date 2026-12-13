# Provider authentication intent IPC

Separate provider-auth-v1 socket, same UID/private directory, bounded 4096-byte protobuf frames and five-second I/O deadline. Status, propose and withdraw only; messages contain no approval, path, secret, OAuth URL or host evidence. An accepted intent is not authentication or execution. Synchronous socket handler cannot await native process effects. Only trusted application host may execute an intent after independent confirmation. Protocol regression source added, not executed.
