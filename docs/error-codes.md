# Códigos de error

Generado por `error_codes_table_is_current`. No editar a mano.

| Código | Módulo | Causa |
| --- | --- | --- |
| 10201 | core::error | Puerto fuera de rango |
| 10202 | core::error | Host vacío |
| 10203 | core::error | Host con caracteres inválidos |
| 10204 | core::error | Usuario vacío |
| 10205 | core::error | Ruta remota vacía |
| 10206 | core::error | Ruta remota con bytes NUL |
| 10207 | core::error | Ruta de llave vacía |
| 10208 | core::error | Nombre vacío |
| 10209 | core::error | Carpeta hija de sí misma |
| 10210 | core::error | Tamaño de PTY inválido |
| 10211 | core::error | Enlace LAN no permitido |
| 10212 | core::error | Nombre de túnel inválido |
| 10401 | core::port_errors | Conexión SSH fallida |
| 10402 | core::port_errors | Autenticación SSH fallida |
| 10403 | core::port_errors | Credenciales rechazadas |
| 10404 | core::port_errors | Conexión cerrada o desconocida |
| 10405 | core::port_errors | No se pudo abrir el PTY |
| 10406 | core::port_errors | Redimensionado de PTY fallido |
| 10407 | core::port_errors | No se pudo cerrar la conexión |
| 10408 | core::port_errors | E/S del transporte fallida |
| 10409 | core::port_errors | Ruta remota no encontrada |
| 10410 | core::port_errors | Permiso remoto denegado |
| 10411 | core::port_errors | Operación de archivos fallida |
| 10412 | core::port_errors | Transferencia cancelada |
| 10413 | core::port_errors | Ruta de transferencia no encontrada |
| 10414 | core::port_errors | Permiso de transferencia denegado |
| 10415 | core::port_errors | El destino ya existe |
| 10416 | core::port_errors | E/S local fallida |
| 10417 | core::port_errors | Transferencia remota fallida |
| 10418 | core::port_errors | Passphrase incorrecta |
| 10419 | core::port_errors | Se requiere passphrase |
| 10420 | core::port_errors | Formato de llave no soportado |
| 10421 | core::port_errors | Archivo de llave no encontrado |
| 10422 | core::port_errors | E/S de llave fallida |
| 10423 | core::port_errors | Almacén de secretos no disponible |
| 10424 | core::port_errors | E/S del almacén de secretos fallida |
| 10425 | core::port_errors | Huella de host inválida |
| 10426 | core::port_errors | E/S de verificación de host fallida |
| 10427 | core::port_errors | Entrada de sesión no encontrada |
| 10428 | core::port_errors | Entrada de sesión en conflicto |
| 10429 | core::port_errors | E/S del repositorio fallida |
| 10430 | core::port_errors | Puerto de túnel en uso |
| 10431 | core::port_errors | No se pudo enlazar el túnel |
| 10432 | core::port_errors | Conexión del túnel fallida |
| 10433 | core::port_errors | Servidor rechazó el reenvío |
| 10434 | core::port_errors | Túnel no encontrado |
| 10435 | core::port_errors | E/S del túnel fallida |
| 10801 | core::tunnel | No se pudo conectar al servidor |
| 10802 | core::tunnel | Llave inválida |
| 10803 | core::tunnel | Contraseña incorrecta |
| 10804 | core::tunnel | Puerto local en uso |
| 20501 | application::establish_connection | La llave del host cambió |
| 20506 | application::establish_connection | Falló el cierre de la conexión |
| 30601 | adapters::secret_store | Almacén de credenciales no disponible |
| 30602 | adapters::secret_store | Fallo de E/S del almacén de credenciales |
| 30701 | adapters::session_repository | Fallo de SQLite en el repositorio |
| 30702 | adapters::session_repository | Fallo al validar una fila del repositorio |
| 30801 | adapters::sftp | No se pudo abrir el subsistema SFTP |
| 30802 | adapters::sftp | Lectura remota corta antes del total anunciado |
| 30803 | adapters::sftp | Error de estado del servidor SFTP |
| 31001 | adapters::ssh_transport | Timeout del handshake SSH |
| 31002 | adapters::ssh_transport | Fallo del handshake SSH |
| 31003 | adapters::ssh_transport | Huella del host inválida al conectar |
| 31004 | adapters::ssh_transport | Fallo al abrir o configurar el PTY |
| 31005 | adapters::ssh_transport | Fallo de E/S del transporte SSH |
| 31006 | adapters::ssh_transport | Fallo al decodificar la llave de autenticación |
| 31007 | adapters::ssh_transport | Fallo o rechazo del reenvío remoto |
| 31101 | adapters::tunnel_runner | Fallo de negociación SOCKS5 |
| 31102 | adapters::tunnel_runner | Fallo de E/S del socket del túnel |
