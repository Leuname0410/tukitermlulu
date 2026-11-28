import type { JSX } from "react";

interface Props {
  message: string;
  code?: number;
}

/** Muestra el código primero y destacado, seguido del mensaje visible del error. */
export function ErrorMessage({ message, code }: Props): JSX.Element {
  return (
    <p role="alert">
      {code === undefined ? (
        message
      ) : (
        <>
          <strong>Error {code}</strong> · {message}
        </>
      )}
    </p>
  );
}
