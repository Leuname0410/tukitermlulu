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
  cancelTunnel: vi.fn<(id: number) => Promise<void>>(),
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
  tunnelFailureCode,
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

  it("should validate syntactic IPv4 and IPv6 listen addresses", () => {
    const base = defaultTunnelInput("local", 7);
    const withBind = (bindAddress: string) => ({
      ...base,
      name: "n",
      bindAddress,
      bindPort: "8080",
      targetPort: "80",
    });
    expect(validateTunnelInput(withBind("300.1.1.1"))).toBeTruthy();
    expect(validateTunnelInput(withBind("127.0.0.1"))).toBeNull();
    expect(validateTunnelInput(withBind("0.0.0.0"))).toBeNull();
    expect(validateTunnelInput(withBind("::1"))).toBeNull();
    expect(validateTunnelInput(withBind("2001:db8::1"))).toBeNull();
  });

  it("should return texts for the 4 failures", () => {
    expect(tunnelFailureText("connection")).toBe("No se pudo conectar al servidor");
    expect(tunnelFailureText("invalid_key")).toBe("Llave inválida");
    expect(tunnelFailureText("invalid_password")).toBe("Contraseña incorrecta");
    expect(tunnelFailureText("port_in_use")).toBe("Puerto local en uso");
  });

  it("should expose a stable code for each tunnel failure", () => {
    expect(tunnelFailureCode("connection")).toBe(10801);
    expect(tunnelFailureCode("invalid_key")).toBe(10802);
    expect(tunnelFailureCode("invalid_password")).toBe(10803);
    expect(tunnelFailureCode("port_in_use")).toBe(10804);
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
    mocks.cancelTunnel.mockResolvedValue(undefined);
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

  it("should cancel the tunnel and keep the switch off when the secret dialog is cancelled", async () => {
    mocks.listTunnels.mockResolvedValue([makeTunnel({ id: 3, name: "DB", status: "stopped" })]);
    mocks.startTunnel.mockResolvedValueOnce({ kind: "needs", prompt: "password" });

    render(<TunnelsView sessions={sessions} />);
    fireEvent.click(await screen.findByRole("switch", { name: "Activar DB" }));
    const dialog = await screen.findByRole("dialog", { name: "Diálogo de secreto" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancelar" }));

    await waitFor(() => expect(mocks.cancelTunnel).toHaveBeenCalledWith(3));
    expect(screen.getByRole("switch", { name: "Activar DB" }).getAttribute("aria-checked")).toBe("false");
    expect(screen.queryByRole("dialog", { name: "Diálogo de secreto" })).toBeNull();
  });

  it("should not keep the password after sending it when a later prompt is answered", async () => {
    mocks.listTunnels.mockResolvedValue([makeTunnel({ id: 1, name: "DB", status: "stopped" })]);
    mocks.startTunnel
      .mockResolvedValueOnce({ kind: "needs", prompt: "password" })
      .mockResolvedValueOnce({ kind: "needs", prompt: "host_key", fingerprint: "SHA256:abc" })
      .mockResolvedValueOnce({ kind: "started" });

    render(<TunnelsView sessions={sessions} />);
    fireEvent.click(await screen.findByRole("switch", { name: "Activar DB" }));
    const dialog = await screen.findByRole("dialog", { name: "Diálogo de secreto" });
    fireEvent.change(within(dialog).getByLabelText("Contraseña"), { target: { value: "secret" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Conectar" }));
    await waitFor(() => expect(mocks.startTunnel).toHaveBeenCalledWith(1, "secret", undefined, undefined));

    fireEvent.click(await screen.findByRole("button", { name: /aceptar/i }));
    await waitFor(() => expect(mocks.startTunnel).toHaveBeenCalledTimes(3));
    expect(mocks.startTunnel).toHaveBeenLastCalledWith(1, undefined, undefined, "SHA256:abc");
  });

  it("should reconnect trusting the shown fingerprint when a tunnel reports a changed host key", async () => {
    mocks.listTunnels.mockResolvedValue([makeTunnel({ id: 4, name: "DB", status: "stopped" })]);
    mocks.startTunnel
      .mockResolvedValueOnce({ kind: "needs", prompt: "host_key_changed", fingerprint: "SHA256:bad" })
      .mockResolvedValueOnce({ kind: "started" });

    render(<TunnelsView sessions={sessions} />);
    fireEvent.click(await screen.findByRole("switch", { name: "Activar DB" }));
    const dialog = await screen.findByRole("dialog", { name: "Huella cambiada" });
    expect(within(dialog).getByRole("alert").textContent).toContain(
      "Puede ser un ataque o una reinstalación del servidor.",
    );

    fireEvent.click(
      within(dialog).getByRole("button", { name: "Reconectar y confiar en la nueva huella" }),
    );

    await waitFor(() =>
      expect(mocks.startTunnel).toHaveBeenLastCalledWith(4, undefined, undefined, "SHA256:bad"),
    );
    expect(mocks.startTunnel).toHaveBeenCalledTimes(2);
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
    await waitFor(() =>
      expect(within(row as HTMLElement).getByRole("alert").textContent).toBe(
        "Error 10802 · Llave inválida",
      ),
    );
    expect(screen.getByRole("switch", { name: "Activar Web" }).getAttribute("aria-checked")).toBe("false");
  });

  it("should show the code from the DTO when a failed tunnel is listed", async () => {
    mocks.listTunnels.mockResolvedValue([
      makeTunnel({ status: "failed", failure: "invalid_key", failureCode: 10802 }),
    ]);

    render(<TunnelsView sessions={sessions} />);

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("Error 10802 · Llave inválida");
    expect(within(alert).getByText("Error 10802").tagName).toBe("STRONG");
  });

  it("should show LAN warning when Permitir LAN is checked", async () => {
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.listTunnels).toHaveBeenCalled());
    const checkbox = screen.getByLabelText("Permitir LAN") as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    fireEvent.click(checkbox);
    expect(screen.getByRole("note").textContent).toMatch(/red local/i);
  });

  it("should send the LAN bind address when Permitir LAN is checked and restore loopback when unchecked", async () => {
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.listTunnels).toHaveBeenCalled());

    fireEvent.click(screen.getByLabelText("Permitir LAN"));
    expect(screen.getByRole("note").textContent).toMatch(/red local/i);
    const listen = screen.getByLabelText("Escuchar en") as HTMLInputElement;
    expect(listen.value).toBe("0.0.0.0");
    fireEvent.change(screen.getByLabelText("Nombre"), { target: { value: "LAN" } });
    fireEvent.change(screen.getByLabelText("Puerto local"), { target: { value: "8080" } });
    fireEvent.change(screen.getByLabelText("Host destino"), { target: { value: "db" } });
    fireEvent.change(screen.getByLabelText("Puerto destino"), { target: { value: "5432" } });
    fireEvent.click(screen.getByRole("button", { name: "Crear túnel" }));

    await waitFor(() => expect(mocks.saveTunnel).toHaveBeenCalledTimes(1));
    expect(mocks.saveTunnel.mock.calls[0]?.[0]).toMatchObject({
      bindAddress: "0.0.0.0",
      allowLan: true,
    });

    expect((screen.getByLabelText("Permitir LAN") as HTMLInputElement).checked).toBe(false);
    expect(screen.queryByLabelText("Escuchar en")).toBeNull();
    fireEvent.change(screen.getByLabelText("Nombre"), { target: { value: "Local" } });
    fireEvent.change(screen.getByLabelText("Puerto local"), { target: { value: "8081" } });
    fireEvent.change(screen.getByLabelText("Puerto destino"), { target: { value: "5432" } });
    fireEvent.click(screen.getByRole("button", { name: "Crear túnel" }));

    await waitFor(() => expect(mocks.saveTunnel).toHaveBeenCalledTimes(2));
    expect(mocks.saveTunnel.mock.calls[1]?.[0]).toMatchObject({
      bindAddress: "127.0.0.1",
      allowLan: false,
    });
  });

  it("should send allInterfaces remote bind when Permitir LAN is checked on a remote tunnel", async () => {
    render(<TunnelsView sessions={sessions} />);
    await waitFor(() => expect(mocks.listTunnels).toHaveBeenCalled());
    fireEvent.change(screen.getByLabelText("Tipo"), { target: { value: "remote" } });
    fireEvent.click(screen.getByLabelText("Permitir LAN"));
    expect((screen.getByLabelText("En el servidor") as HTMLSelectElement).value).toBe("allInterfaces");
    fireEvent.change(screen.getByLabelText("Nombre"), { target: { value: "Remoto" } });
    fireEvent.change(screen.getByLabelText("Puerto destino"), { target: { value: "3000" } });
    fireEvent.click(screen.getByRole("button", { name: "Crear túnel" }));

    await waitFor(() => expect(mocks.saveTunnel).toHaveBeenCalled());
    expect(mocks.saveTunnel.mock.calls[0]?.[0]).toMatchObject({
      kind: "remote",
      remoteBind: "allInterfaces",
      allowLan: true,
      remotePort: null,
    });
  });

  it("should preload the form when Editar is clicked and save with the tunnel id", async () => {
    mocks.listTunnels.mockResolvedValue([
      makeTunnel({ id: 2, name: "DB", bindPort: 8080, targetHost: "db", targetPort: 5432 }),
    ]);
    render(<TunnelsView sessions={sessions} />);
    const row = (await screen.findByText("DB")).closest("li") as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: "Editar" }));

    expect(screen.getByRole("heading", { name: "Editar túnel" })).toBeTruthy();
    expect((screen.getByLabelText("Nombre") as HTMLInputElement).value).toBe("DB");
    expect((screen.getByLabelText("Puerto local") as HTMLInputElement).value).toBe("8080");
    fireEvent.change(screen.getByLabelText("Puerto local"), { target: { value: "9000" } });
    fireEvent.click(screen.getByRole("button", { name: "Guardar túnel" }));

    await waitFor(() =>
      expect(mocks.saveTunnel).toHaveBeenCalledWith(expect.objectContaining({ id: 2, bindPort: 9000 })),
    );
  });

  it("should disable Editar when the tunnel is active or reconnecting", async () => {
    mocks.listTunnels.mockResolvedValue([
      makeTunnel({ id: 1, name: "Activo", status: "active" }),
      makeTunnel({ id: 2, name: "Reconectando", status: "reconnecting" }),
    ]);
    render(<TunnelsView sessions={sessions} />);
    for (const name of ["Activo", "Reconectando"]) {
      const row = (await screen.findByText(name)).closest("li") as HTMLElement;
      const button = within(row).getByRole("button", { name: "Editar" }) as HTMLButtonElement;
      expect(button.disabled).toBe(true);
      expect(button.title).toBe("Detén el túnel para editarlo");
    }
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
