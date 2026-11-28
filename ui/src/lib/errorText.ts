import { isCommandError } from "./api";

/** Módulos de la banda 5xx (ADR-008); la UI no define causas en este ticket. */
export const UI_MODULE = {
  App: 501,
  Connect: 502,
  Dialogs: 503,
  Layout: 504,
  Lib: 505,
  Sessions: 506,
  Sftp: 507,
  Tabs: 508,
  Terminal: 509,
  Tunnels: 510,
} as const;

/** Añade el código estable al mensaje visible, cuando lo hay. */
export function withCode(message: string, code?: number): string {
  return code === undefined ? message : `Error ${code} · ${message}`;
}

/** Texto visible de un error: con código si es del backend, mensaje o fallback en caso contrario. */
export function errorText(error: unknown, fallback: string): string {
  if (isCommandError(error)) {
    return withCode(error.message, error.code);
  }
  return error instanceof Error ? error.message : fallback;
}
