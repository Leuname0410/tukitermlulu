# ADR-008: Códigos de error numéricos por módulo

**Estado:** Aceptado (2026-11-28)
**Fecha:** 2026-11-28

## Contexto
El humano quiere que un código en el log (p. ej. `10526`) diga directamente dónde y cómo falló algo, sin leer el mensaje. La auditoría de logs (T-50a–f) ya garantiza que todo error capturado se registra; falta un identificador estable.

## Decisión
1. **Formato `MMMEE`** (5 dígitos, `u32` al serializar):
   - `MMM` = módulo (`ErrorModule`), 100–599;
   - `EE` = causa dentro del módulo, 01–99. El `00` no se usa.
2. **Bandas por capa:** `1xx` core, `2xx` application, `3xx` adapters, `4xx` desktop, `5xx` UI. Un número por archivo de módulo de cada crate (y por carpeta de `ui/src`).
3. **`ErrorModule`** vive en `core` (`crates/core/src/error_code.rs`): un `enum` `#[repr(u16)]` con discriminantes **explícitos**. `ErrorCode { module, reason: u8 }` con `Display` = `MMMEE`. `core` no depende de `serde`: el número se serializa en `desktop` (`CommandError.code`). Sin dependencias nuevas.
4. **Cada error tipado** (`DomainError`, los errores de puertos de `port_errors.rs`, `ConnectError`, `SessionError`) implementa el trait `ErrorCoded { fn code(&self) -> ErrorCode }`. Cada variante tiene **un** código, asignado a su módulo "hogar". El `match` es exhaustivo, así que una variante nueva sin código no compila.
5. **Fallos que se colapsan** (un `map_err` de adapters que convierte causas distintas en la misma variante) usan constantes propias del módulo del adapter (`pub const SFTP_SHORT_READ: ErrorCode = …`), para que el código distinga la causa real.
6. **En los logs:** todo `warn!`/`error!` que lleve un error añade `code = %err.code()`. **En la UI:** `CommandError` serializa `code`. La UI lo muestra discretamente junto al mensaje ("Error 30526") y `logUiError` lo reenvía al backend; los errores propios de la UI usan la banda `5xx`.
7. **Estabilidad:** un código publicado no se reutiliza ni cambia de significado. `docs/error-codes.md` es la tabla código → módulo → causa, y la genera un test: falla si la tabla no está al día o si hay códigos duplicados.

## Consecuencias
- Un soporte puede pedir solo el código, y el diagnóstico (T-34b) los incluye.
- Coste: una tabla más que mantener. El test la mantiene honesta.
- Descartado: códigos de texto (`E_SFTP_READ`), porque el humano pidió numéricos, y hashes automáticos, porque no son estables.

## Revisión (humano, 2026-11-28): código y error visibles con claridad
- La UI muestra siempre el código **primero y destacado**, seguido del mensaje: `Error 30826 · No se pudo conectar al servidor`. Ya no va entre paréntesis al final.
- Aplica también a los 4 fallos de túnel de la fila, cada uno con su código.
- El análisis de la causa se hace en el código, con `docs/error-codes.md` y el log (T-70f).
