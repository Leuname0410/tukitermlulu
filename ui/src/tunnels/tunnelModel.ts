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

export function defaultTunnelInput(kind: TunnelKind, sessionId: number): TunnelFormValues {
  return {
    sessionId,
    name: "",
    kind,
    bindAddress: "127.0.0.1",
    bindPort: "",
    remoteBind: "",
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

export function validateTunnelInput(values: TunnelFormValues): string | null {
  if (values.name.trim() === "") return "El nombre es obligatorio";
  const localPort = parsePort(values.bindPort);
  if (values.kind !== "remote") {
    if (localPort === null) return "El puerto local debe estar entre 1 y 65535";
  }
  if (values.kind === "remote") {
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

export function toTunnelInput(values: TunnelFormValues): TunnelInput {
  const input: TunnelInput = {
    sessionId: values.sessionId,
    name: values.name.trim(),
    kind: values.kind,
    bindAddress: values.bindAddress.trim() || "127.0.0.1",
    allowLan: values.allowLan,
    autoStart: values.autoStart,
  };
  const bp = parsePort(values.bindPort);
  if (bp !== null) input.bindPort = bp;
  if (values.kind === "remote") {
    input.remoteBind = values.remoteBind.trim() || "0.0.0.0";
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

