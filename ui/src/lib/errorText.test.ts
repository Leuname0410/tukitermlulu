import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { logUiError } from "./api";
import { UI_MODULE, withCode } from "./errorText";

vi.mock("@tauri-apps/api/core", () => ({ Channel: class {}, invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: vi.fn() }));

describe("error text with codes", () => {
  it("should append the code when one is available", () => {
    expect(withCode("No se pudo conectar", 31001)).toBe(
      "No se pudo conectar (Error 31001)",
    );
  });

  it("should return the message untouched when there is no code", () => {
    expect(withCode("No se pudo conectar")).toBe("No se pudo conectar");
  });

  it("should expose the ui module band without inventing reasons", () => {
    expect(UI_MODULE.App).toBe(501);
    expect(UI_MODULE.Tunnels).toBe(510);
    expect(Object.keys(UI_MODULE)).toHaveLength(10);
  });

  it("should forward the code to log_ui_error when the error carries one", () => {
    vi.mocked(invoke).mockReturnValue(new Promise(() => {}));

    logUiError("connect", { kind: "io", message: "fallo", code: 30826 });

    expect(vi.mocked(invoke)).toHaveBeenCalledWith("log_ui_error", {
      scope: "connect",
      message: "io: fallo",
      code: 30826,
    });
  });
});
