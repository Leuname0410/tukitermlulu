import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { logUiError, pickKeyFile } from "../lib/api";
import { KeyPathField } from "./KeyPathField";

vi.mock("../lib/api", () => ({ pickKeyFile: vi.fn(), logUiError: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.mocked(pickKeyFile).mockReset();
  vi.mocked(logUiError).mockReset();
});

describe("KeyPathField [T-81d]", () => {
  it("should fill the path with the file chosen in the system dialog", async () => {
    vi.mocked(pickKeyFile).mockResolvedValue("C:/keys/server.pem");
    const onChange = vi.fn();
    render(<KeyPathField value="" onChange={onChange} />);

    fireEvent.click(screen.getByRole("button", { name: "Examinar…" }));

    await waitFor(() => expect(onChange).toHaveBeenCalledWith("C:/keys/server.pem"));
  });

  it("should keep the current path when the dialog is cancelled", async () => {
    vi.mocked(pickKeyFile).mockResolvedValue(null);
    const onChange = vi.fn();
    render(<KeyPathField value="/home/a/.ssh/id_ed25519" onChange={onChange} />);

    fireEvent.click(screen.getByRole("button", { name: "Examinar…" }));

    await waitFor(() => expect(pickKeyFile).toHaveBeenCalledTimes(1));
    expect(onChange).not.toHaveBeenCalled();
  });

  it("should log and keep the field usable when the dialog fails", async () => {
    vi.mocked(pickKeyFile).mockRejectedValue(new Error("dialog unavailable"));
    const onChange = vi.fn();
    render(<KeyPathField value="" onChange={onChange} />);

    fireEvent.click(screen.getByRole("button", { name: "Examinar…" }));
    await waitFor(() => expect(logUiError).toHaveBeenCalledWith("auth.pickKeyFile", expect.any(Error)));

    fireEvent.change(screen.getByLabelText("Ruta de llave"), { target: { value: "/k" } });
    expect(onChange).toHaveBeenCalledWith("/k");
  });
});
