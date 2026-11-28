import { useEffect, useState, type JSX } from "react";
import {
  cancelTunnel,
  deleteTunnel,
  listTunnels,
  logUiError,
  onTunnels,
  saveTunnel,
  startTunnel,
  stopTunnel,
  type SessionDto,
  type TunnelDto,
  type TunnelInput,
  type TunnelStartResponse,
} from "../lib/api";
import { HostKeyDialog } from "../dialogs/HostKeyDialog";
import { SecretDialog } from "../dialogs/SecretDialog";
import { mergeTunnels } from "./tunnelModel";
import { TunnelForm } from "./TunnelForm";
import { TunnelRow } from "./TunnelRow";

interface Props {
  sessions: readonly SessionDto[];
}

type Prompt =
  | { kind: "password"; tunnelId: number }
  | { kind: "passphrase"; tunnelId: number }
  | { kind: "host_key"; tunnelId: number; fingerprint: string }
  | { kind: "host_key_changed"; tunnelId: number; fingerprint: string };

export function TunnelsView({ sessions }: Props): JSX.Element {
  const [tunnels, setTunnels] = useState<readonly TunnelDto[]>([]);
  const [editing, setEditing] = useState<TunnelDto | null>(null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  // Solo la huella aprobada espera al siguiente intento; los secretos nunca se guardan en el estado.
  const [approvedFingerprint, setApprovedFingerprint] = useState<string | undefined>(undefined);

  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    void (async () => {
      try {
        const initial = await listTunnels();
        if (active) setTunnels(initial);
      } catch (err) {
        logUiError("tunnels.list", err);
      }
      try {
        const unlisten = await onTunnels((next) => {
          if (active) setTunnels((cur) => mergeTunnels(cur.length ? cur : next, next));
        });
        if (active) stop = unlisten;
        else unlisten();
      } catch (err) {
        logUiError("tunnels.subscribe", err);
      }
    })();
    return () => { active = false; stop?.(); };
  }, []);

  async function handleSave(input: TunnelInput): Promise<void> {
    try {
      const saved = await saveTunnel(input);
      setTunnels((cur) => [...cur.filter((t) => t.id !== saved.id), saved]);
    } catch (err) {
      logUiError("tunnels.save", err);
      throw err;
    }
  }

  async function handleStart(id: number, secrets: { password?: string; passphrase?: string; approvedFingerprint?: string } = {}): Promise<void> {
    try {
      const res: TunnelStartResponse = await startTunnel(id, secrets.password, secrets.passphrase, secrets.approvedFingerprint);
      if (res.kind === "needs") {
        if (res.prompt === "host_key" || res.prompt === "host_key_changed") setPrompt({ kind: res.prompt, tunnelId: id, fingerprint: res.fingerprint ?? "" });
        else if (res.prompt === "password") setPrompt({ kind: "password", tunnelId: id });
        else setPrompt({ kind: "passphrase", tunnelId: id });
        return;
      }
      if (res.kind === "failed") {
        setTunnels((cur) => cur.map((t) => t.id === id ? { ...t, status: "failed", failure: res.failure } : t));
      }
      setApprovedFingerprint(undefined);
    } catch (err) {
      logUiError("tunnels.start", err);
    }
  }

  async function handleToggle(id: number, on: boolean): Promise<void> {
    if (on) {
      setApprovedFingerprint(undefined);
      await handleStart(id);
    } else {
      try { await stopTunnel(id); } catch (err) { logUiError("tunnels.stop", err); }
    }
  }

  async function handleDelete(id: number): Promise<void> {
    if (!window.confirm("¿Borrar este túnel?")) return;
    try {
      await deleteTunnel(id);
      setTunnels((cur) => cur.filter((t) => t.id !== id));
    } catch (err) {
      logUiError("tunnels.delete", err);
    }
  }

  async function closePrompt(): Promise<void> {
    const id = prompt?.tunnelId;
    setPrompt(null);
    setApprovedFingerprint(undefined);
    if (id === undefined) return;
    try {
      await cancelTunnel(id);
    } catch (err) {
      logUiError("tunnels.cancel", err);
    }
  }

  async function submitSecret(value: string): Promise<void> {
    if (!prompt) return;
    const secret = prompt.kind === "password" ? { password: value } : { passphrase: value };
    const id = prompt.tunnelId;
    setPrompt(null);
    await handleStart(id, { ...secret, approvedFingerprint });
  }

  async function acceptHostKey(): Promise<void> {
    if (!prompt || (prompt.kind !== "host_key" && prompt.kind !== "host_key_changed")) return;
    setApprovedFingerprint(prompt.fingerprint);
    const id = prompt.tunnelId;
    setPrompt(null);
    await handleStart(id, { approvedFingerprint: prompt.fingerprint });
  }

  const sessionName = (id: number) => sessions.find((s) => s.id === id)?.name ?? `Sesión ${id}`;
  const promptTunnel = prompt ? tunnels.find((t) => t.id === prompt.tunnelId) : undefined;
  const promptHost = promptTunnel ? sessionName(promptTunnel.sessionId) : "";

  return (
    <section aria-label="Túneles">
      <h2>Túneles</h2>
      <ul>
        {tunnels.map((t) => (
          <TunnelRow
            key={t.id}
            tunnel={t}
            sessionName={sessionName(t.sessionId)}
            onToggle={(id, on) => void handleToggle(id, on)}
            onEdit={(id) => setEditing(tunnels.find((t) => t.id === id) ?? null)}
            onDelete={(id) => void handleDelete(id)}
          />
        ))}
      </ul>
      <TunnelForm
        key={editing ? `edit-${editing.id}` : "new"}
        sessions={sessions}
        editing={editing ?? undefined}
        onSave={handleSave}
        onCancelEdit={() => setEditing(null)}
      />
      {prompt?.kind === "password" && (
        <SecretDialog kind="password" offerRemember={false} onSubmit={(v) => void submitSecret(v)} onCancel={() => void closePrompt()} />
      )}
      {prompt?.kind === "passphrase" && (
        <SecretDialog kind="passphrase" offerRemember={false} onSubmit={(v) => void submitSecret(v)} onCancel={() => void closePrompt()} />
      )}
      {(prompt?.kind === "host_key" || prompt?.kind === "host_key_changed") && prompt && (
        <HostKeyDialog host={promptHost} fingerprint={prompt.fingerprint} changed={prompt.kind === "host_key_changed"} onAccept={() => void acceptHostKey()} onCancel={() => void closePrompt()} />
      )}
    </section>
  );
}
