# Política de seguridad

## English summary

Supported version: `0.1.x-beta`. Report vulnerabilities privately via this repository's **GitHub Security Advisories** ("Report a vulnerability"); never open a public issue and do not send emails. We aim to respond within 7 days. Scope: host key verification, secret handling, tunnels and SFTP path traversal. Unsigned binaries are out of scope (a documented decision).

## Versiones soportadas

| Versión | Soporte |
|---|---|
| `0.1.x-beta` | Sí: se corrigen problemas de seguridad en beta nuevas. |
| Versiones anteriores | No. |

## Cómo reportar una vulnerabilidad

Usa **GitHub Security Advisories** de este repositorio: pestaña *Security* → **Report a vulnerability**. **No** abras un issue público y **no** envíes correos: el aviso privado evita exponer el detalle antes de publicar la corrección.

Incluye versión, sistema operativo, pasos para reproducir y, si aplica, el código `Error NNNNN` y el diagnóstico exportado. **No pegues contraseñas, passphrases ni llaves privadas.**

Plazo orientativo de respuesta: **7 días**. Si el informe está fuera de alcance, se indicará el motivo en el aviso privado.

## Alcance

- Verificación de la llave del host (TOFU) y del diálogo de confirmación «Reconectar y confiar».
- Manejo de secretos: contraseñas en el keyring del SO solo si se marca «Recordar»; passphrases solo en memoria y borradas con `zeroize`; llaves importadas copiadas a la carpeta de datos de la app con permisos restringidos; nunca se registran secretos en logs, errores ni eventos.
- Túneles local, remoto y SOCKS, en particular el enlace y la exposición a la LAN.
- Path traversal en SFTP: navegación, subidas, bajadas, renombrados y enlaces.

## Fuera de alcance

- **Binarios sin firmar.** Esta beta no lleva firma de código: SmartScreen (Windows) y Gatekeeper (macOS) pueden mostrar avisos. Es una decisión documentada y ya conocida (véanse las notas de instalación del README), no una vulnerabilidad del cliente.
- Dependencias de terceros no incluidas en un binario publicado; repórtalas a su proyecto de origen.
