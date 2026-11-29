import { logUiError, pickKeyFile } from "../lib/api";

interface KeyPathFieldProps {
  value: string;
  onChange: (path: string) => void;
}

/** Ruta de la llave privada: se escribe o se elige con el diálogo del sistema. */
export function KeyPathField({ value, onChange }: KeyPathFieldProps) {
  async function browse(): Promise<void> {
    try {
      const path = await pickKeyFile();
      if (path !== null) {
        onChange(path);
      }
    } catch (cause) {
      logUiError("auth.pickKeyFile", cause);
    }
  }

  return (
    <div className="key-path-field">
      <label>
        Ruta de llave
        <input value={value} onChange={(event) => onChange(event.target.value)} />
      </label>
      <button type="button" onClick={() => void browse()}>
        Examinar…
      </button>
    </div>
  );
}
