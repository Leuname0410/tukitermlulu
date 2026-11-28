import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { logUiError } from "./api";
import { UI_MODULE, errorText, withCode } from "./errorText";

vi.mock("@tauri-apps/api/core", () => ({ Channel: vi.fn(), invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: vi.fn() }));

describe("error text with codes", () => {
  it("should show the code first when one is available", () => {
    expect(withCode("No se pudo conectar", 31002)).toBe(
      "Error 31002 · No se pudo conectar",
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

describe("errorText", () => {
  it("should show the code first when a CommandError carries one", () => {
    expect(errorText({ kind: "io", message: "msg", code: 30826 }, "fallback")).toBe(
      "Error 30826 · msg",
    );
  });

  it("should return the plain message when a CommandError has no code", () => {
    expect(errorText({ kind: "io", message: "msg" }, "fallback")).toBe("msg");
  });

  it("should return the message of a plain Error", () => {
    expect(errorText(new Error("boom"), "fallback")).toBe("boom");
  });

  it("should use the fallback for any other value", () => {
    expect(errorText(null, "fallback")).toBe("fallback");
    expect(errorText(42, "fallback")).toBe("fallback");
  });
});
