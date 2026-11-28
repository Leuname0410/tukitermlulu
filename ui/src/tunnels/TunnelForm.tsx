import { useState, type JSX } from "react";
import type { SessionDto, TunnelInput } from "../lib/api";
import { defaultTunnelInput, toTunnelInput, validateTunnelInput, type TunnelFormValues } from "./tunnelModel";

interface Props {
  sessions: readonly SessionDto[];
  onSave: (input: TunnelInput) => Promise<void>;
}

const KINDS = [
  { value: "local", label: "Local" },
  { value: "remote", label: "Remoto" },
  { value: "dynamic", label: "Dinámico/SOCKS" },
] as const;

export function TunnelForm({ sessions, onSave }: Props): JSX.Element {
  const [values, setValues] = useState<TunnelFormValues>(() => defaultTunnelInput("local", sessions[0]?.id ?? 0));
  const [error, setError] = useState<string | null>(null);

  function set<K extends keyof TunnelFormValues>(key: K, value: TunnelFormValues[K]): void {
    setValues((v) => ({ ...v, [key]: value }));
  }

  function handleKind(kind: TunnelFormValues["kind"]): void {
    setValues((v) => ({ ...defaultTunnelInput(kind, v.sessionId), name: v.name, bindPort: v.bindPort, remotePort: v.remotePort, targetHost: v.targetHost, targetPort: v.targetPort, allowLan: v.allowLan, autoStart: v.autoStart }));
  }

  async function submit(e: React.FormEvent): Promise<void> {
    e.preventDefault();
    const msg = validateTunnelInput(values);
    if (msg) { setError(msg); return; }
    setError(null);
    try {
      await onSave(toTunnelInput(values));
      setValues((v) => ({ ...defaultTunnelInput(v.kind, v.sessionId) }));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <form aria-label="Nuevo túnel" onSubmit={(e) => void submit(e)}>
      <label>Sesión
        <select value={String(values.sessionId)} onChange={(e) => set("sessionId", Number(e.target.value))}>
          {sessions.map((s) => <option key={s.id} value={String(s.id)}>{s.name}</option>)}
        </select>
      </label>
      <label>Tipo
        <select value={values.kind} onChange={(e) => handleKind(e.target.value as TunnelFormValues["kind"])}>
          {KINDS.map((k) => <option key={k.value} value={k.value}>{k.label}</option>)}
        </select>
      </label>
      <label>Nombre<input value={values.name} onChange={(e) => set("name", e.target.value)} /></label>
      {values.kind !== "remote" ? (
        <label>Puerto local<input value={values.bindPort} onChange={(e) => set("bindPort", e.target.value)} /></label>
      ) : (
        <label>Puerto remoto<input value={values.remotePort} onChange={(e) => set("remotePort", e.target.value)} placeholder="Asignado por el servidor" /></label>
      )}
      {values.kind !== "dynamic" && (
        <>
          <label>Host destino<input value={values.targetHost} onChange={(e) => set("targetHost", e.target.value)} /></label>
          <label>Puerto destino<input value={values.targetPort} onChange={(e) => set("targetPort", e.target.value)} /></label>
        </>
      )}
      <label><input type="checkbox" checked={values.allowLan} onChange={(e) => set("allowLan", e.target.checked)} />Permitir LAN</label>
      {values.allowLan && <p role="note">Exponer en LAN permite conexiones desde tu red local.</p>}
      <label><input type="checkbox" checked={values.autoStart} onChange={(e) => set("autoStart", e.target.checked)} />Iniciar al abrir la app</label>
      {error && <p role="alert">{error}</p>}
      <button type="submit">Crear túnel</button>
    </form>
  );
}
