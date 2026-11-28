import { useState, type FormEvent, type JSX } from "react";
import type { SessionDto, TunnelDto, TunnelInput } from "../lib/api";
import { errorText } from "../lib/errorText";
import {
  defaultTunnelInput,
  formValuesFromTunnel,
  toTunnelInput,
  validateTunnelInput,
  type TunnelFormValues,
} from "./tunnelModel";

interface Props {
  sessions: readonly SessionDto[];
  editing?: TunnelDto;
  onSave: (input: TunnelInput) => Promise<void>;
  onCancelEdit?: () => void;
}

const KINDS = [
  { value: "local", label: "Local" },
  { value: "remote", label: "Remoto" },
  { value: "dynamic", label: "Dinámico/SOCKS" },
] as const;

/** Activar LAN elige un bind explícito; desactivarlo vuelve a los valores seguros. */
function withLanBind(values: TunnelFormValues, allowLan: boolean): TunnelFormValues {
  const loopback = values.bindAddress === "127.0.0.1" || values.bindAddress === "::1";
  return {
    ...values,
    allowLan,
    bindAddress: allowLan ? (loopback ? "0.0.0.0" : values.bindAddress) : "127.0.0.1",
    remoteBind: allowLan ? "allInterfaces" : "localhost",
  };
}

export function TunnelForm({ sessions, editing, onSave, onCancelEdit }: Props): JSX.Element {
  const [values, setValues] = useState<TunnelFormValues>(() =>
    editing ? formValuesFromTunnel(editing) : defaultTunnelInput("local", sessions[0]?.id ?? 0),
  );
  const [error, setError] = useState<string | null>(null);
  const title = editing ? "Editar túnel" : "Nuevo túnel";

  function set<K extends keyof TunnelFormValues>(key: K, value: TunnelFormValues[K]): void {
    setValues((v) => ({ ...v, [key]: value }));
  }

  function handleKind(kind: TunnelFormValues["kind"]): void {
    setValues((v) =>
      withLanBind(
        {
          ...defaultTunnelInput(kind, v.sessionId),
          name: v.name,
          bindPort: v.bindPort,
          remotePort: v.remotePort,
          targetHost: v.targetHost,
          targetPort: v.targetPort,
          allowLan: v.allowLan,
          autoStart: v.autoStart,
        },
        v.allowLan,
      ),
    );
  }

  async function submit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const msg = validateTunnelInput(values);
    if (msg !== null) {
      setError(msg);
      return;
    }
    setError(null);
    try {
      await onSave(toTunnelInput(values, editing?.id));
      if (editing) onCancelEdit?.();
      else setValues((v) => ({ ...defaultTunnelInput(v.kind, v.sessionId) }));
    } catch (err) {
      // log-exempt: TunnelsView ya registra este fallo con logUiError; aquí solo se muestra.
      setError(errorText(err, String(err)));
    }
  }

  return (
    <form aria-label={title} onSubmit={(event) => void submit(event)}>
      <h3>{title}</h3>
      <label>
        Sesión
        <select value={String(values.sessionId)} onChange={(e) => set("sessionId", Number(e.target.value))}>
          {sessions.map((s) => <option key={s.id} value={String(s.id)}>{s.name}</option>)}
        </select>
      </label>
      <label>
        Tipo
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
      <label>
        <input
          type="checkbox"
          checked={values.allowLan}
          onChange={(e) => setValues((v) => withLanBind(v, e.target.checked))}
        />
        Permitir LAN
      </label>
      {values.allowLan && <p role="note">Exponer en LAN permite conexiones desde tu red local.</p>}
      {values.allowLan && values.kind === "remote" && (
        <label>
          En el servidor
          <select value={values.remoteBind} onChange={(e) => set("remoteBind", e.target.value)}>
            <option value="localhost">localhost</option>
            <option value="allInterfaces">todas las interfaces</option>
          </select>
        </label>
      )}
      {values.allowLan && values.kind !== "remote" && (
        <label>Escuchar en<input value={values.bindAddress} onChange={(e) => set("bindAddress", e.target.value)} /></label>
      )}
      <label>
        <input type="checkbox" checked={values.autoStart} onChange={(e) => set("autoStart", e.target.checked)} />
        Iniciar al abrir la app
      </label>
      {error !== null && <p role="alert">{error}</p>}
      <button type="submit">{editing ? "Guardar túnel" : "Crear túnel"}</button>
      {editing && (
        <button type="button" onClick={onCancelEdit}>
          Cancelar
        </button>
      )}
    </form>
  );
}
