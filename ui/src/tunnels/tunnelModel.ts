import type { TunnelDto, TunnelFailure, TunnelInput, TunnelKind } from "../lib/api";

export interface TunnelFormValues {
  sessionId: number;
  name: string;
  kind: TunnelKind;
  bindAddress: string;
  bindPort: string;
  remoteBind: string;
  remotePort: string;
  targetHost: string;
  targetPort: string;
  allowLan: boolean;
  autoStart: boolean;
}

const FAILURE_TEXT: Record<TunnelFailure, string> = {
  connection: "No se pudo conectar al servidor",
  invalid_key: "Llave inválida",
  invalid_password: "Contraseña incorrecta",
  port_in_use: "Puerto local en uso",
};

/** Códigos de `core::tunnel` (ADR-008), en el mismo orden que `TunnelFailure`. */
const FAILURE_CODE: Record<TunnelFailure, number> = {
  connection: 10801,
  invalid_key: 10802,
  invalid_password: 10803,
  port_in_use: 10804,
};

export function defaultTunnelInput(kind: TunnelKind, sessionId: number): TunnelFormValues {
  return {
    sessionId,
    name: "",
    kind,
    bindAddress: "127.0.0.1",
    bindPort: "",
    remoteBind: "localhost",
    remotePort: "",
    targetHost: "localhost",
    targetPort: "",
    allowLan: false,
    autoStart: false,
  };
}

function parsePort(value: string): number | null {
  if (value.trim() === "") return null;
  const n = Number(value);
  if (!Number.isInteger(n) || n < 1 || n > 65535) return null;
  return n;
}

function isIpv4Address(value: string): boolean {
  const parts = value.split(".");
  return (
    parts.length === 4 &&
    parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255)
  );
}

function isIpv6Address(value: string): boolean {
  if ((value.match(/::/g) ?? []).length > 1) return false;
  const [head = "", tail] = value.split("::");
  const groups = (part: string): string[] => (part === "" ? [] : part.split(":"));
  const headGroups = groups(head);
  const tailGroups = tail === undefined ? [] : groups(tail);
  const validGroup = (group: string): boolean => /^[0-9a-fA-F]{1,4}$/.test(group);
  if (tail === undefined) {
    return headGroups.length === 8 && headGroups.every(validGroup);
  }
  return (
    headGroups.length + tailGroups.length < 8 &&
    [...headGroups, ...tailGroups].every(validGroup)
  );
}

export function isValidBindAddress(value: string): boolean {
  const address = value.trim();
  return isIpv4Address(address) || isIpv6Address(address);
}

export function validateTunnelInput(values: TunnelFormValues): string | null {
  if (values.name.trim() === "") return "El nombre es obligatorio";
  const localPort = parsePort(values.bindPort);
  if (values.kind !== "remote") {
    if (!isValidBindAddress(values.bindAddress)) {
      return "La dirección de escucha debe ser una IP válida";
    }
    if (localPort === null) return "El puerto local debe estar entre 1 y 65535";
  }
  if (values.kind === "remote") {
    if (values.remoteBind !== "localhost" && values.remoteBind !== "allInterfaces") {
      return "Selecciona dónde escuchar en el servidor";
    }
    const rp = values.remotePort.trim();
    if (rp !== "" && parsePort(rp) === null) return "El puerto remoto debe estar entre 1 y 65535";
  }
  if (values.kind !== "dynamic") {
    if (values.targetHost.trim() === "") return "El host destino es obligatorio";
    const tp = parsePort(values.targetPort);
    if (tp === null) return "El puerto destino debe estar entre 1 y 65535";
  }
  return null;
}

export function tunnelFailureText(failure: TunnelFailure): string {
  return FAILURE_TEXT[failure];
}

/** Código estable de un fallo, para cuando el DTO todavía no lo trae. */
export function tunnelFailureCode(failure: TunnelFailure): number {
  return FAILURE_CODE[failure];
}

export function tunnelSummary(
  tunnel: Pick<
    TunnelDto,
    "kind" | "bindAddress" | "bindPort" | "remoteBind" | "remotePort" | "targetHost" | "targetPort"
  >,
): string {
  if (tunnel.kind === "dynamic") {
    return `SOCKS ${tunnel.bindAddress ?? "127.0.0.1"}:${tunnel.bindPort ?? ""}`;
  }
  if (tunnel.kind === "remote") {
    return `${tunnel.remoteBind ?? "0.0.0.0"}:${tunnel.remotePort ?? ""} → ${tunnel.targetHost ?? ""}:${tunnel.targetPort ?? ""}`;
  }
  return `${tunnel.bindAddress ?? "127.0.0.1"}:${tunnel.bindPort ?? ""} → ${tunnel.targetHost ?? ""}:${tunnel.targetPort ?? ""}`;
}

export function mergeTunnels(_current: readonly TunnelDto[], incoming: readonly TunnelDto[]): TunnelDto[] {
  return [...incoming];
}

/** Precarga el formulario desde un túnel guardado, normalizando el bind remoto. */
export function formValuesFromTunnel(tunnel: TunnelDto): TunnelFormValues {
  return {
    sessionId: tunnel.sessionId,
    name: tunnel.name,
    kind: tunnel.kind,
    bindAddress: tunnel.bindAddress ?? "127.0.0.1",
    bindPort: tunnel.bindPort === undefined ? "" : String(tunnel.bindPort),
    remoteBind:
      tunnel.remoteBind === undefined || tunnel.remoteBind === "localhost"
        ? "localhost"
        : "allInterfaces",
    remotePort: tunnel.remotePort === undefined ? "" : String(tunnel.remotePort),
    targetHost: tunnel.targetHost ?? "localhost",
    targetPort: tunnel.targetPort === undefined ? "" : String(tunnel.targetPort),
    allowLan: tunnel.allowLan,
    autoStart: tunnel.autoStart,
  };
}

export function toTunnelInput(values: TunnelFormValues, id?: number): TunnelInput {
  const input: TunnelInput = {
    sessionId: values.sessionId,
    name: values.name.trim(),
    kind: values.kind,
    bindAddress: values.bindAddress.trim() || "127.0.0.1",
    allowLan: values.allowLan,
    autoStart: values.autoStart,
    ...(id === undefined ? {} : { id }),
  };
  const bp = parsePort(values.bindPort);
  if (bp !== null) input.bindPort = bp;
  if (values.kind === "remote") {
    input.remoteBind = values.remoteBind === "allInterfaces" ? "allInterfaces" : "localhost";
    const rp = parsePort(values.remotePort);
    input.remotePort = rp;
  }
  if (values.kind !== "dynamic") {
    input.targetHost = values.targetHost.trim() || "localhost";
    const tp = parsePort(values.targetPort);
    if (tp !== null) input.targetPort = tp;
  }
  return input;
}

