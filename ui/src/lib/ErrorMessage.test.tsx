import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ErrorMessage } from "./ErrorMessage";

afterEach(cleanup);

describe("ErrorMessage", () => {
  it("should show the code first in bold inside an alert when a code is available", () => {
    render(<ErrorMessage message="No se pudo conectar al servidor" code={30826} />);

    const alert = screen.getByRole("alert");
    expect(alert.textContent).toBe("Error 30826 · No se pudo conectar al servidor");
    const code = within(alert).getByText("Error 30826");
    expect(code.tagName).toBe("STRONG");
    expect(alert.firstElementChild).toBe(code);
  });

  it("should show only the message inside an alert when there is no code", () => {
    render(<ErrorMessage message="Llave inválida" />);

    const alert = screen.getByRole("alert");
    expect(alert.textContent).toBe("Llave inválida");
    expect(alert.querySelector("strong")).toBeNull();
  });
});
