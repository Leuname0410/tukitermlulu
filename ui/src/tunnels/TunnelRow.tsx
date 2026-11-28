import type { JSX } from "react";
import type { TunnelDto } from "../lib/api";
import { ErrorMessage } from "../lib/ErrorMessage";
import { tunnelFailureCode, tunnelFailureText, tunnelSummary } from "./tunnelModel";

interface Props {
  tunnel: TunnelDto;
  sessionName: string;
  onToggle: (id: number, on: boolean) => void;
  onEdit: (id: number) => void;
  onDelete: (id: number) => void;
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

const STATUS_LABEL: Record<TunnelDto["status"], string> = {
  stopped: "detenido",
  starting: "conectando",
  active: "activo",
  reconnecting: "reconectando",
  failed: "error",
};

export function TunnelRow({ tunnel, sessionName, onToggle, onEdit, onDelete }: Props): JSX.Element {
  const on = tunnel.status === "active" || tunnel.status === "starting" || tunnel.status === "reconnecting";
  const locked = tunnel.status === "active" || tunnel.status === "reconnecting";
  const failureMsg = tunnel.failure ? tunnelFailureText(tunnel.failure) : null;
  const failureCode =
    tunnel.failureCode ?? (tunnel.failure === undefined ? undefined : tunnelFailureCode(tunnel.failure));
  return (
    <li>
      <div>
        <strong>{tunnel.name}</strong> <span>({sessionName})</span>
      </div>
      <div>{tunnelSummary(tunnel)}</div>
      <label>
        <span className="sr-only">Activar {tunnel.name}</span>
        <input
          type="checkbox"
          role="switch"
          aria-checked={on}
          aria-label={`Activar ${tunnel.name}`}
          checked={on}
          onChange={(e) => onToggle(tunnel.id, e.target.checked)}
        />
      </label>
      <span aria-label={`Estado ${STATUS_LABEL[tunnel.status]}`}>● {STATUS_LABEL[tunnel.status]}</span>
      {failureMsg && <ErrorMessage message={failureMsg} code={failureCode} />}
      <span>{formatBytes(tunnel.bytesIn + tunnel.bytesOut)}</span>
      <button
        type="button"
        disabled={locked}
        title={locked ? "Detén el túnel para editarlo" : undefined}
        onClick={() => onEdit(tunnel.id)}
      >
        Editar
      </button>
      <button type="button" onClick={() => onDelete(tunnel.id)}>Borrar</button>
    </li>
  );
}
