# Changelog

Todos los cambios notables de este proyecto se documentan en este archivo.
El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/) y el proyecto adopta [Semantic Versioning](https://semver.org/lang/es/).

## [0.1.0-beta.2] - 2026-11-29

### Corregido
- La conexión con llave privada fallaba siempre (`missing field has_passphrase`).
- Tauri bloqueaba los eventos del backend: no se veía el progreso de las transferencias, el estado de los túneles en vivo ni se podían soltar archivos desde el sistema.

### Añadido
- Botón "Examinar…" para elegir la llave privada con el explorador de archivos del sistema.
- Los logs se guardan en `logs/` junto al ejecutable cuando esa carpeta es escribible; si no (MSI en `Program Files`, `.deb`, AppImage) y siempre en macOS, en la carpeta de logs de la aplicación.

## [0.1.0-beta.1] - 2026-11-28

Primera versión beta funcional de tukitermlulu, cliente SSH/SFTP de escritorio inspirado en MobaXterm.

### Añadido
- Gestor de sesiones en árbol con carpetas: crear, editar, duplicar y borrar.
- Terminal SSH con xterm.js, pestañas, splits y WebGL con fallback automático.
- Llaves OpenSSH, PEM (PKCS#1/PKCS#8) y PPK v2/v3, con soporte de passphrase.
- SFTP sobre la misma conexión: sidebar que sigue el directorio de la terminal, navegación, menú contextual y arrastrar y soltar.
- Transferencias en pipeline con progreso, cancelación y cola, sin cargar archivos completos en memoria.
- Túneles local, remoto y SOCKS de un clic, con reconexión automática.
- Diagnóstico exportable para informes de incidencias.
- Códigos de error `Error NNNNN` en mensajes y logs.

### Seguridad
- Verificación TOFU de la huella del host con diálogo y confirmación explícita de «Reconectar y confiar».
- Contraseñas en el keyring del SO solo si se marca «Recordar»; passphrases solo en memoria, borradas con zeroize; las llaves importadas se copian a la carpeta de datos de la app.
- Logs sin secretos, con guardias automáticas que fallan el gate si un error se captura sin registrar.
- CSP estricta que permite únicamente el IPC local.
- Túneles en loopback por defecto: exponerlos a la LAN requiere una acción explícita.

### Conocido
- Sin firma de código: SmartScreen (Windows) y Gatekeeper (macOS) pueden mostrar avisos.
- Un túnel inactivo con la conexión muerta solo se detecta en el siguiente uso (sin keepalive).
- QA manual de macOS y Windows contra servidores reales pendiente.

[0.1.0-beta.1]: https://github.com/Leuname0410/tukitermlulu/releases/tag/v0.1.0-beta.1
[0.1.0-beta.2]: https://github.com/Leuname0410/tukitermlulu/releases/tag/v0.1.0-beta.2
