import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TunnelDto, TunnelInput, TunnelStartResponse } from "../lib/api";

const mocks = vi.hoisted(() => ({
  listTunnels: vi.fn<() => Promise<TunnelDto[]>>(),
  saveTunnel: vi.fn<(input: TunnelInput) => Promise<TunnelDto>>(),
  deleteTunnel: vi.fn<(id: number) => Promise<void>>(),
  startTunnel: vi.fn<
    (id: number, password?: string, passphrase?: string, approvedFingerprint?: string) => Promise<TunnelStartResponse>
  >(),
  stopTunnel: vi.fn<(id: number) => Promise<void>>(),
  onTunnels: vi.fn<(listener: (tunnels: TunnelDto[]) => void) => Promise<() => void>>(),
  logUiError: vi.fn<(scope: string, error: unknown) => void>(),
}));

vi.mock("../lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../lib/api")>();
  return { ...actual, ...mocks };
});

import { TunnelsView } from "./TunnelsView";
import {
  defaultTunnelInput,
  mergeTunnels,
  tunnelFailureText,
  tunnelSummary,
  validateTunnelInput,
} from "./tunnelModel";

function makeTunnel(overrides: Partial<TunnelDto> = {}): TunnelDto {
  return {
    id: 1,
    sessionId: 7,
    name: "Local 8080",
    kind: "local",
    bindAddress: "127.0.0.1",
    bindPort: 8080,
    targetHost: "db",
    targetPort: 5432,
    allowLan: false,
    autoStart: false,
    status: "stopped",
    bytesIn: 0,
    bytesOut: 0,
    connections: 0,
    ...overrides,
  };
}

const sessions = [
  {
    id: 7,
    name: "Prod",
    host: "prod.example",
    port: 22,
    username: "alice",
    auth: { kind: "password" as const, remember: false },
    folder: null,
    passwordSaved: false,
    shellIntegration: true,
  },
];

function tunnelsHandler(): (tunnels: TunnelDto[]) => void {
  const call = mocks.onTunnels.mock.calls[0];
  if (!call) throw new Error("onTunnels not called");
  return call[0];
}

describe("tunnelModel", () => {
  it("should provide defaults per type", () => {
    expect(defaultTunnelInput("local", 7)).toMatchObject({
      sessionId: 7,
      kind: "local",
      bindAddress: "127.0.0.1",
      targetHost: "localhost",
      allowLan: false,
      autoStart: false,
    });
    expect(defaultTunnelInput("remote", 7)).toMatchObject({
      kind: "remote",
      bindAddress: "127.0.0.1",
      targetHost: "localhost",
    });
    expect(defaultTunnelInput("dynamic", 7)).toMatchObject({
      kind: "dynamic",
      bindAddress: "127.0.0.1",
      allowLan: false,
    });
  });

  it("should validate port ranges", () => {
    const base = defaultTunnelInput("local", 7);
    expect(validateTunnelInput({ ...base, name: "n", bindPort: "0", targetPort: "80" })).toBeTruthy();
    expect(validateTunnelInput({ ...base, name: "n", bindPort: "70000", targetPort: "80" })).toBeTruthy();
    expect(validateTunnelInput({ ...base, name: "n", bindPort: "8080", targetPort: "80" })).toBeNull();
  });

  it("should return texts for the 4 failures", () => {
    expect(tunnelFailureText("connection")).toBe("No se pudo conectar al servidor");
    expect(tunnelFailureText("invalid_key")).toBe("Llave inválida");
    expect(tunnelFailureText("invalid_password")).toBe("Contraseña incorrecta");
    expect(tunnelFailureText("port_in_use")).toBe("Puerto local en uso");
  });

  it("should build summaries for the 3 types", () => {
    expect(
      tunnelSummary({ kind: "local", bindAddress: "127.0.0.1", bindPort: 8080, targetHost: "db", targetPort: 5432 }),
    ).toBe("127.0.0.1:8080 → db:5432");
    expect(
      tunnelSummary({ kind: "remote", remoteBind: "0.0.0.0", remotePort: 9000, targetHost: "localhost", targetPort: 3000 }),
    ).toBe("0.0.0.0:9000 → localhost:3000");
    expect(tunnelSummary({ kind: "dynamic", bindAddress: "127.0.0.1", bindPort: 1080 })).toBe(
      "SOCKS 127.0.0.1:1080",
    );
  });

  it("should merge incoming event updating status and bytes", () => {
    const current = [makeTunnel({ id: 1, status: "stopped", bytesIn: 0, bytesOut: 0 })];
    const incoming = [makeTunnel({ id: 1, status: "active", bytesIn: 1024, bytesOut: 2048 })];
    const merged = mergeTunnels(current, incoming);
    expect(merged).toHaveLength(1);
    expect(merged[0]).toMatchObject({ id: 1, status: "active", bytesIn: 1024, bytesOut: 2048 });
  });
});

describe("TunnelsView", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listTunnels.mockResolvedValue([]);
    mocks.onTunnels.mockResolvedValue(() => {});
    mocks.saveTunnel.mockImplementation(async (input) =>
      makeTunnel({
        id: 10,
        ...input,
        remotePort: input.remotePort ?? undefined,
        status: "stopped",
        bytesIn: 0,
        bytesOut: 0,
        connections: 0,
      }),
    );
    mocks.startTunnel.mockResolvedValue({ kind: "started" });
    mocks.stopTunnel.mockResolvedValue(undefined);
    mocks.deleteTunnel.mockResolvedValue(undefined);
  });

  afterEach(cleanup);

  it("should create a local tunnel with defaults and show it in the list", async () => {
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.listTunnels).toHaveBeenCalled());

    fireEvent.change(screen.getByLabelText("Sesión"), { target: { value: "7" } });
    fireEvent.change(screen.getByLabelText("Tipo"), { target: { value: "local" } });
    fireEvent.change(screen.getByLabelText("Nombre"), { target: { value: "Mi túnel" } });
    fireEvent.change(screen.getByLabelText("Puerto local"), { target: { value: "8080" } });
    fireEvent.change(screen.getByLabelText("Host destino"), { target: { value: "db" } });
    fireEvent.change(screen.getByLabelText("Puerto destino"), { target: { value: "5432" } });
    fireEvent.click(screen.getByRole("button", { name: "Crear túnel" }));

    await waitFor(() => expect(mocks.saveTunnel).toHaveBeenCalled());
    const input = mocks.saveTunnel.mock.calls[0]?.[0];
    expect(input).toMatchObject({
      sessionId: 7,
      kind: "local",
      bindAddress: "127.0.0.1",
      bindPort: 8080,
      targetHost: "db",
      targetPort: 5432,
    });
    expect(await screen.findByText("Mi túnel")).toBeTruthy();
  });

  it("should handle needs password prompt then start and become active on event", async () => {
    const tunnel = makeTunnel({ id: 1, name: "DB", status: "stopped" });
    mocks.listTunnels.mockResolvedValue([tunnel]);
    mocks.startTunnel
      .mockResolvedValueOnce({ kind: "needs", prompt: "password" })
      .mockResolvedValueOnce({ kind: "started" });

    render(<TunnelsView sessions={sessions} />);
    const sw = await screen.findByRole("switch", { name: "Activar DB" });
    fireEvent.click(sw);

    await waitFor(() => expect(mocks.startTunnel).toHaveBeenCalledWith(1, undefined, undefined, undefined));
    const dialog = await screen.findByRole("dialog", { name: "Diálogo de secreto" });
    fireEvent.change(within(dialog).getByLabelText("Contraseña"), { target: { value: "secret" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Conectar" }));

    await waitFor(() => expect(mocks.startTunnel).toHaveBeenCalledWith(1, "secret", undefined, undefined));
    act(() => {
      tunnelsHandler()([makeTunnel({ id: 1, name: "DB", status: "active" })]);
    });
    await waitFor(() =>
      expect(screen.getByRole("switch", { name: "Activar DB" }).getAttribute("aria-checked")).toBe("true"),
    );
  });

  it("should show invalid key failure and keep switch off when start fails", async () => {
    const tunnel = makeTunnel({ id: 2, name: "Web", status: "stopped" });
    mocks.listTunnels.mockResolvedValue([tunnel]);
    mocks.startTunnel.mockResolvedValueOnce({ kind: "failed", failure: "invalid_key" });

    render(<TunnelsView sessions={sessions} />);
    const sw = await screen.findByRole("switch", { name: "Activar Web" });
    fireEvent.click(sw);

    await waitFor(() => expect(mocks.startTunnel).toHaveBeenCalledWith(2, undefined, undefined, undefined));
    const row = sw.closest("li") ?? sw.parentElement;
    expect(row).toBeTruthy();
    await waitFor(() => expect(within(row as HTMLElement).getByRole("alert").textContent).toContain("Llave inválida"));
    expect(screen.getByRole("switch", { name: "Activar Web" }).getAttribute("aria-checked")).toBe("false");
  });

  it("should show LAN warning when Permitir LAN is checked", async () => {
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.listTunnels).toHaveBeenCalled());
    const checkbox = screen.getByLabelText("Permitir LAN") as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    fireEvent.click(checkbox);
    expect(screen.getByRole("note").textContent).toMatch(/red local/i);
  });

  it("should call unlisten on unmount", async () => {
    const unlisten = vi.fn();
    mocks.onTunnels.mockResolvedValue(unlisten);
    const { unmount } = render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.onTunnels).toHaveBeenCalled());
    unmount();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("should call logUiError on catch", async () => {
    mocks.listTunnels.mockRejectedValueOnce(new Error("boom"));
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.logUiError).toHaveBeenCalledWith("tunnels.list", expect.anything()));
  });
});
