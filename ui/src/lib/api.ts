import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";

export type AuthArgs =
  | { kind: "password"; remember: boolean }
  | { kind: "key"; path: string; hasPassphrase: boolean };

export interface ConnectArgs {
  sessionId?: number;
  host: string;
  port: number;
  username: string;
  auth: AuthArgs;
  password?: string;
  passphrase?: string;
  approvedFingerprint?: string;
  rows: number;
  cols: number;
}

export type ConnectResponse =
  | { kind: "connected"; connectionId: number; channelId: number }
  | { kind: "needs_host_key_approval"; fingerprint: string }
  | { kind: "needs_password" }
  | { kind: "needs_passphrase" };

export type AuthDto =
  | { kind: "password"; remember: boolean }
  | { kind: "key"; path: string; hasPassphrase: boolean };

export interface SessionInput {
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthDto;
  folder?: number | null;
  shellIntegration?: boolean;
}

export type PasswordInput =
  | { kind: "keep" }
  | { kind: "set"; value: string }
  | { kind: "forget" };

export interface SessionDto {
  id: number;
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthDto;
  folder: number | null;
  passwordSaved: boolean;
  shellIntegration: boolean;
}

export interface FolderDto {
  id: number;
  name: string;
  parent: number | null;
}

export interface FolderInput {
  id?: number;
  name: string;
  parent?: number | null;
}

export interface CommandError {
  kind: string;
  message: string;
  code?: number;
  fingerprint?: string;
}

export type TransferDirection = "download" | "upload";

export type TransferState =
  | "queued"
  | "running"
  | "done"
  | "failed"
  | "cancelled";

export interface TransferDto {
  id: number;
  connectionId: number;
  direction: TransferDirection;
  remote: string;
  local: string;
  state: TransferState;
  transferred: number;
  total: number | null;
  error: string | null;
}

export type TunnelKind = "local" | "remote" | "dynamic";
export type TunnelStatus = "stopped" | "starting" | "active" | "reconnecting" | "failed";
export type TunnelFailure =
  | "connection"
  | "invalid_key"
  | "invalid_password"
  | "port_in_use";

export interface TunnelInput {
  id?: number;
  sessionId: number;
  name: string;
  kind: TunnelKind;
  bindAddress?: string;
  bindPort?: number;
  remoteBind?: string;
  remotePort?: number | null;
  targetHost?: string;
  targetPort?: number;
  allowLan: boolean;
  autoStart: boolean;
}

export interface TunnelDto {
  id: number;
  sessionId: number;
  name: string;
  kind: TunnelKind;
  bindAddress?: string;
  bindPort?: number;
  remoteBind?: string;
  remotePort?: number;
  targetHost?: string;
  targetPort?: number;
  allowLan: boolean;
  autoStart: boolean;
  status: TunnelStatus;
  failure?: TunnelFailure;
  failureCode?: number;
  bytesIn: number;
  bytesOut: number;
  connections: number;
}

export type TunnelStartResponse =
  | { kind: "started" }
  | { kind: "needs"; prompt: "host_key" | "host_key_changed" | "password" | "passphrase"; fingerprint?: string }
  | { kind: "failed"; failure: TunnelFailure };

export interface EntryDto {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  permissions?: number;
}

/** Evento de arrastre del SO, con coordenadas físicas relativas al webview. */
export type FileDropEvent =
  | { kind: "over"; x: number; y: number }
  | { kind: "drop"; paths: string[]; x: number; y: number }
  | { kind: "leave" };

export interface TerminalHandlers {
  onData: (bytes: Uint8Array) => void;
  onClosed: (exitStatus: number | null) => void;
  onCwd?: (path: string) => void;
}

// El backend serializa las variantes de ConnectResponse en snake_case y sus campos
// como connection_id / channel_id; aquí se normalizan a camelCase para la UI.
// ConnectArgs y CommandError ya son camelCase. Tauri convierte las claves de invoke
// (channelId, onOutput, ...) a los parámetros snake_case de los comandos Rust.
type UnknownRecord = Record<string, unknown>;

function asRecord(value: unknown): UnknownRecord {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error("El backend devolvió una respuesta inesperada de la terminal");
  }
  return value as UnknownRecord;
}

function readNumber(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isInteger(value)) {
    throw new Error(`El backend devolvió ${field} inválido`);
  }
  return value;
}

function readString(value: unknown, field: string): string {
  if (typeof value !== "string") {
    throw new Error(`El backend devolvió ${field} inválido`);
  }
  return value;
}

function readBoolean(value: unknown, field: string): boolean {
  if (typeof value !== "boolean") {
    throw new Error(`El backend devolvió ${field} inválido`);
  }
  return value;
}

function readOptionalNumber(value: unknown, field: string): number | null {
  if (value === null || value === undefined) {
    return null;
  }
  return readNumber(value, field);
}

function readOptionalNumberField(value: unknown, field: string): number | undefined {
  if (value === undefined || value === null) {
    return undefined;
  }
  return readNumber(value, field);
}

function readOptionalStringField(value: unknown, field: string): string | undefined {
  if (value === undefined || value === null) {
    return undefined;
  }
  return readString(value, field);
}

function parseAuth(value: unknown): AuthDto {
  const auth = asRecord(value);
  switch (auth.kind) {
    case "password":
      return { kind: "password", remember: readBoolean(auth.remember, "remember") };
    case "key":
      return {
        kind: "key",
        path: readString(auth.path, "path"),
        hasPassphrase: readBoolean(auth.hasPassphrase, "hasPassphrase"),
      };
    default:
      throw new Error("El backend devolvió un método de autenticación desconocido");
  }
}

function parseSessionDto(value: unknown): SessionDto {
  const session = asRecord(value);
  return {
    id: readNumber(session.id, "id"),
    name: readString(session.name, "name"),
    host: readString(session.host, "host"),
    port: readNumber(session.port, "port"),
    username: readString(session.username, "username"),
    auth: parseAuth(session.auth),
    folder: readOptionalNumber(session.folder, "folder"),
    passwordSaved: readBoolean(session.passwordSaved, "passwordSaved"),
    shellIntegration: readBoolean(session.shellIntegration, "shellIntegration"),
  };
}

function parseSessionList(value: unknown): SessionDto[] {
  if (!Array.isArray(value)) {
    throw new Error("El backend devolvió una lista de sesiones inválida");
  }
  return value.map(parseSessionDto);
}

function parseFolderDto(value: unknown): FolderDto {
  const folder = asRecord(value);
  return {
    id: readNumber(folder.id, "id"),
    name: readString(folder.name, "name"),
    parent: readOptionalNumber(folder.parent, "parent"),
  };
}

function parseFolderList(value: unknown): FolderDto[] {
  if (!Array.isArray(value)) {
    throw new Error("El backend devolvió una lista de carpetas inválida");
  }
  return value.map(parseFolderDto);
}

function parseConnectResponse(value: unknown): ConnectResponse {
  const response = asRecord(value);
  switch (response.kind) {
    case "connected":
      return {
        kind: "connected",
        connectionId: readNumber(response.connection_id, "connection_id"),
        channelId: readNumber(response.channel_id, "channel_id"),
      };
    case "needs_host_key_approval":
      if (typeof response.fingerprint !== "string") {
        throw new Error("El backend devolvió una huella de host inválida");
      }
      return { kind: "needs_host_key_approval", fingerprint: response.fingerprint };
    case "needs_password":
      return { kind: "needs_password" };
    case "needs_passphrase":
      return { kind: "needs_passphrase" };
    default:
      throw new Error("El backend devolvió una respuesta de conexión desconocida");
  }
}

function parseCwd(value: unknown): string {
  return readString(asRecord(value).path, "path");
}

function parseExitStatus(value: unknown): number | null {
  const message = asRecord(value);
  const status = message.exit_status;
  if (status === null) {
    return null;
  }
  return readNumber(status, "exit_status");
}

function readNullableNumber(value: unknown, field: string): number | null {
  if (value === null) {
    return null;
  }
  return readNumber(value, field);
}

function readNullableString(value: unknown, field: string): string | null {
  if (value === null) {
    return null;
  }
  return readString(value, field);
}

function parseTransfer(value: unknown): TransferDto {
  const job = asRecord(value);
  const direction = job.direction;
  if (direction !== "download" && direction !== "upload") {
    throw new Error("El backend devolvió una dirección de transferencia inválida");
  }
  const state = job.state;
  if (
    state !== "queued" &&
    state !== "running" &&
    state !== "done" &&
    state !== "failed" &&
    state !== "cancelled"
  ) {
    throw new Error("El backend devolvió un estado de transferencia inválido");
  }
  return {
    id: readNumber(job.id, "id"),
    connectionId: readNumber(job.connectionId, "connectionId"),
    direction,
    remote: readString(job.remote, "remote"),
    local: readString(job.local, "local"),
    state,
    transferred: readNumber(job.transferred, "transferred"),
    total: readNullableNumber(job.total, "total"),
    error: readNullableString(job.error, "error"),
  };
}

function parseTransferList(value: unknown): TransferDto[] {
  if (!Array.isArray(value)) {
    throw new Error("El backend devolvió una lista de transferencias inválida");
  }
  return value.map(parseTransfer);
}

function readTunnelKind(value: unknown): TunnelKind {
  if (value !== "local" && value !== "remote" && value !== "dynamic") {
    throw new Error("El backend devolvió un tipo de túnel inválido");
  }
  return value;
}

function readTunnelStatus(value: unknown): TunnelStatus {
  if (
    value !== "stopped" &&
    value !== "starting" &&
    value !== "active" &&
    value !== "reconnecting" &&
    value !== "failed"
  ) {
    throw new Error("El backend devolvió un estado de túnel inválido");
  }
  return value;
}

function readTunnelFailure(value: unknown): TunnelFailure {
  if (
    value !== "connection" &&
    value !== "invalid_key" &&
    value !== "invalid_password" &&
    value !== "port_in_use"
  ) {
    throw new Error("El backend devolvió un fallo de túnel inválido");
  }
  return value;
}

function parseTunnel(value: unknown): TunnelDto {
  const tunnel = asRecord(value);
  const failure = readOptionalStringField(tunnel.failure, "failure");
  const failureCode = readOptionalNumberField(tunnel.failureCode, "failureCode");
  return {
    id: readNumber(tunnel.id, "id"),
    sessionId: readNumber(tunnel.sessionId, "sessionId"),
    name: readString(tunnel.name, "name"),
    kind: readTunnelKind(tunnel.kind),
    bindAddress: readOptionalStringField(tunnel.bindAddress, "bindAddress"),
    bindPort: readOptionalNumberField(tunnel.bindPort, "bindPort"),
    remoteBind: readOptionalStringField(tunnel.remoteBind, "remoteBind"),
    remotePort: readOptionalNumberField(tunnel.remotePort, "remotePort"),
    targetHost: readOptionalStringField(tunnel.targetHost, "targetHost"),
    targetPort: readOptionalNumberField(tunnel.targetPort, "targetPort"),
    allowLan: readBoolean(tunnel.allowLan, "allowLan"),
    autoStart: readBoolean(tunnel.autoStart, "autoStart"),
    status: readTunnelStatus(tunnel.status),
    ...(failure === undefined ? {} : { failure: readTunnelFailure(failure) }),
    ...(failureCode === undefined ? {} : { failureCode }),
    bytesIn: readNumber(tunnel.bytesIn, "bytesIn"),
    bytesOut: readNumber(tunnel.bytesOut, "bytesOut"),
    connections: readNumber(tunnel.connections, "connections"),
  };
}

function parseTunnelList(value: unknown): TunnelDto[] {
  if (!Array.isArray(value)) {
    throw new Error("El backend devolvió una lista de túneles inválida");
  }
  return value.map(parseTunnel);
}

function parseTunnelStart(value: unknown): TunnelStartResponse {
  const response = asRecord(value);
  switch (response.kind) {
    case "started":
      return { kind: "started" };
    case "needs": {
      const prompt = response.prompt;
      if (
        prompt !== "host_key" &&
        prompt !== "host_key_changed" &&
        prompt !== "password" &&
        prompt !== "passphrase"
      ) {
        throw new Error("El backend devolvió una petición de túnel inválida");
      }
      const fingerprint = readOptionalStringField(response.fingerprint, "fingerprint");
      return {
        kind: "needs",
        prompt,
        ...(fingerprint === undefined ? {} : { fingerprint }),
      };
    }
    case "failed":
      return { kind: "failed", failure: readTunnelFailure(response.failure) };
    default:
      throw new Error("El backend devolvió una respuesta de túnel desconocida");
  }
}

function parseEntry(value: unknown): EntryDto {
  const entry = asRecord(value);
  return {
    name: readString(entry.name, "name"),
    path: readString(entry.path, "path"),
    isDir: readBoolean(entry.isDir, "isDir"),
    size: readNumber(entry.size, "size"),
    permissions: readOptionalNumberField(entry.permissions, "permissions"),
  };
}

function parseEntryList(value: unknown): EntryDto[] {
  if (!Array.isArray(value)) {
    throw new Error("El backend devolvió una lista de entradas inválida");
  }
  return value.map(parseEntry);
}

/** Conecta una pestaña y entrega la salida del PTY a los handlers, sin estado de React. */
export async function connect(
  tabId: number,
  args: ConnectArgs,
  handlers: TerminalHandlers,
): Promise<ConnectResponse> {
  const onOutput = new Channel<unknown>();
  const onClosed = new Channel<unknown>();
  const onCwd = new Channel<unknown>();

  onOutput.onmessage = (message) => {
    if (!(message instanceof ArrayBuffer)) {
      return;
    }
    handlers.onData(new Uint8Array(message));
  };
  onClosed.onmessage = (message) => {
    handlers.onClosed(parseExitStatus(message));
  };
  onCwd.onmessage = (message) => {
    try {
      handlers.onCwd?.(parseCwd(message));
    } catch (error) {
      logUiError("terminal.onCwd", error);
    }
  };

  const response = await invoke<unknown>("connect", { tabId, args, onOutput, onClosed, onCwd });
  return parseConnectResponse(response);
}

/** Escribe bytes raw en el PTY indicado por el header x-channel-id. */
export async function terminalWrite(channelId: number, data: Uint8Array): Promise<void> {
  await invoke("terminal_write", data, {
    headers: { "x-channel-id": String(channelId) },
  });
}

/** Ajusta el tamaño del PTY indicado. */
export async function terminalResize(channelId: number, rows: number, cols: number): Promise<void> {
  await invoke("terminal_resize", { channelId, rows, cols });
}

/** Cierra una conexión y sus PTY asociados. */
export async function disconnect(connectionId: number): Promise<void> {
  await invoke("disconnect", { connectionId });
}

/** Olvida los secretos retenidos por el backend para la pestaña. */
export async function closeTab(tabId: number): Promise<void> {
  await invoke("close_tab", { tabId });
}

/** Lista las sesiones guardadas sin exponer sus contraseñas. */
export async function listSessions(): Promise<SessionDto[]> {
  return parseSessionList(await invoke<unknown>("list_sessions"));
}

/** Crea una sesión; la contraseña se envía solo cuando el usuario la tecleó. */
export async function createSession(input: SessionInput, password?: string): Promise<SessionDto> {
  return parseSessionDto(
    await invoke<unknown>("create_session", { input, password: password ?? null }),
  );
}

/** Actualiza una sesión e indica qué hacer con la contraseña guardada. */
export async function updateSession(
  id: number,
  input: SessionInput,
  password: PasswordInput,
): Promise<void> {
  await invoke("update_session", { id, input, password });
}

/** Duplica una sesión sin copiar secretos. */
export async function duplicateSession(id: number): Promise<SessionDto> {
  return parseSessionDto(await invoke<unknown>("duplicate_session", { id }));
}

/** Borra una sesión y su secreto asociado. */
export async function deleteSession(id: number): Promise<void> {
  await invoke("delete_session", { id });
}

/** Lista las carpetas del gestor de sesiones. */
export async function listFolders(): Promise<FolderDto[]> {
  return parseFolderList(await invoke<unknown>("list_folders"));
}

/** Inserta o actualiza una carpeta; sin id se asigna el siguiente disponible. */
export async function saveFolder(folder: FolderInput): Promise<FolderDto> {
  return parseFolderDto(
    await invoke<unknown>("save_folder", {
      id: folder.id ?? null,
      name: folder.name,
      parent: folder.parent ?? null,
    }),
  );
}

/** Borra una carpeta y aplica las reglas del repositorio a sus descendientes. */
export async function deleteFolder(id: number): Promise<void> {
  await invoke("delete_folder", { id });
}

/** Encola una descarga en un directorio local existente. */
export async function enqueueDownload(
  connectionId: number,
  remote: string,
  localDir: string,
): Promise<number> {
  return readNumber(
    await invoke<unknown>("enqueue_download", { connectionId, remote, localDir }),
    "id",
  );
}

/** Encola una subida de un archivo local al directorio remoto indicado. */
export async function enqueueUpload(
  connectionId: number,
  localPath: string,
  remoteDir: string,
): Promise<number> {
  return readNumber(
    await invoke<unknown>("enqueue_upload", { connectionId, localPath, remoteDir }),
    "id",
  );
}

/** Cancela un trabajo encolado o en marcha. */
export async function cancelTransfer(id: number): Promise<void> {
  await invoke("cancel_transfer", { id });
}

/** Elimina los trabajos terminados, fallidos o cancelados. */
export async function clearTransfers(): Promise<void> {
  await invoke("clear_transfers");
}

/** Devuelve el estado actual de la cola de transferencias. */
export async function listTransfers(): Promise<TransferDto[]> {
  return parseTransferList(await invoke<unknown>("list_transfers"));
}

/** Lista los túneles guardados con su estado en vivo. */
export async function listTunnels(): Promise<TunnelDto[]> {
  return parseTunnelList(await invoke<unknown>("tunnel_list"));
}

/** Crea o actualiza un túnel sin enviar secretos. */
export async function saveTunnel(input: TunnelInput): Promise<TunnelDto> {
  return parseTunnel(await invoke<unknown>("tunnel_save", { input }));
}

/** Borra un túnel, deteniéndolo antes si está activo. */
export async function deleteTunnel(id: number): Promise<void> {
  await invoke("tunnel_delete", { id });
}

/** Enciende un túnel con los secretos que la UI haya recogido. */
export async function startTunnel(
  id: number,
  password?: string,
  passphrase?: string,
  approvedFingerprint?: string,
): Promise<TunnelStartResponse> {
  return parseTunnelStart(
    await invoke<unknown>("tunnel_start", {
      id,
      password: password ?? null,
      passphrase: passphrase ?? null,
      approvedFingerprint: approvedFingerprint ?? null,
    }),
  );
}

/** Apaga el túnel indicado. */
export async function stopTunnel(id: number): Promise<void> {
  await invoke("tunnel_stop", { id });
}

/** Cancela un prompt y descarta la conexión compartida de su sesión. */
export async function cancelTunnel(id: number): Promise<void> {
  await invoke("tunnel_cancel", { id });
}

/** Devuelve el directorio inicial de SFTP de la conexión indicada. */
export async function sftpHome(connectionId: number): Promise<string> {
  return readString(await invoke<unknown>("sftp_home", { connectionId }), "home");
}

/** Lista el directorio remoto indicado con carpetas primero y orden por nombre. */
export async function sftpList(connectionId: number, path: string): Promise<EntryDto[]> {
  return parseEntryList(await invoke<unknown>("sftp_list", { connectionId, path }));
}

/** Crea un directorio en la conexión indicada. */
export async function sftpMkdir(connectionId: number, path: string): Promise<void> {
  await invoke("sftp_mkdir", { connectionId, path });
}

/** Renombra una entrada remota. */
export async function sftpRename(connectionId: number, from: string, to: string): Promise<void> {
  await invoke("sftp_rename", { connectionId, from, to });
}

/** Elimina una entrada remota. */
export async function sftpRemove(connectionId: number, path: string): Promise<void> {
  await invoke("sftp_remove", { connectionId, path });
}

/** Cambia los permisos Unix de una entrada remota. */
export async function sftpChmod(connectionId: number, path: string, mode: number): Promise<void> {
  await invoke("sftp_chmod", { connectionId, path, mode });
}

/** Abre el diálogo nativo para elegir la llave privada; `null` si se cancela. */
export async function pickKeyFile(): Promise<string | null> {
  const selected = await open({ title: "Elegir llave privada", multiple: false, directory: false });
  return typeof selected === "string" ? selected : null;
}

/** Devuelve la carpeta de Descargas del sistema para guardar sin diálogo nativo. */
export async function downloadsDir(): Promise<string> {
  return readString(await invoke<unknown>("downloads_dir"), "downloadsDir");
}

/** Genera el informe de diagnóstico en Descargas y devuelve su ruta. */
export async function exportDiagnostics(): Promise<string> {
  return readString(await invoke<unknown>("export_diagnostics"), "diagnosticsPath");
}

/** Suscribe la UI a los cambios de la cola, descartando cargas mal formadas. */
export async function onTransfers(listener: (jobs: TransferDto[]) => void): Promise<() => void> {
  const unlisten = await listen<unknown>("transfers", (event) => {
    try {
      listener(parseTransferList(event.payload));
    } catch (error) {
      logUiError("transfers.parse", error);
    }
  });
  return () => {
    unlisten();
  };
}

/** Suscribe la UI a los cambios de estado y contadores de los túneles. */
export async function onTunnels(listener: (tunnels: TunnelDto[]) => void): Promise<() => void> {
  const unlisten = await listen<unknown>("tunnels", (event) => {
    try {
      listener(parseTunnelList(event.payload));
    } catch (error) {
      logUiError("onTunnels", error);
    }
  });
  return () => {
    unlisten();
  };
}

/** Suscribe la UI a los archivos arrastrados desde el sistema operativo. */
export async function onFileDrop(listener: (event: FileDropEvent) => void): Promise<() => void> {
  const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload;
    switch (payload.type) {
      case "enter":
      case "over":
        listener({ kind: "over", x: payload.position.x, y: payload.position.y });
        break;
      case "drop":
        listener({
          kind: "drop",
          paths: payload.paths,
          x: payload.position.x,
          y: payload.position.y,
        });
        break;
      case "leave":
        listener({ kind: "leave" });
        break;
    }
  });
  return () => {
    unlisten();
  };
}

/** Estrecha un error IPC; Option::None se serializa como fingerprint: null. */
export function isCommandError(value: unknown): value is CommandError {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const candidate = value as UnknownRecord;
  const fingerprint =
    candidate.fingerprint === undefined ||
    candidate.fingerprint === null ||
    typeof candidate.fingerprint === "string";
  const code = candidate.code === undefined || typeof candidate.code === "number";
  return (
    fingerprint &&
    code &&
    typeof candidate.kind === "string" &&
    typeof candidate.message === "string"
  );
}

/** Envía un error de la UI al log del backend sin bloquear ni lanzar. */
export function logUiError(scope: string, error: unknown): void {
  let message: string;
  let code: number | undefined;
  if (isCommandError(error)) {
    message = `${error.kind}: ${error.message}`;
    code = error.code;
  } else if (error instanceof Error) {
    message = `${error.name}: ${error.message}`;
  } else {
    message = String(error);
  }

  // No hay dónde registrar un fallo del propio registro: ésta es la única
  // excepción permitida a la regla de loguear todo catch de la UI.
  void invoke("log_ui_error", {
    scope,
    message,
    ...(code === undefined ? {} : { code }),
  }).catch(() => {});

  const meta = import.meta as unknown as { env?: UnknownRecord };
  if (meta.env?.DEV === true) {
    console.error(scope, error);
  }
}
