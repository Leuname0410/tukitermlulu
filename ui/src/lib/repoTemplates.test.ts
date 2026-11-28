// @ts-expect-error -- @types/node no está instalado; Vitest ejecuta este test en Node.
import { existsSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Los tests se ejecutan desde ui/ (npm --prefix ui run test).
const pathFromUi = (relativePath: string): string => `../${relativePath}`;

const read = (relativePath: string): string =>
  readFileSync(pathFromUi(relativePath), "utf8");

describe("repository templates", () => {
  it("should provide a security policy and issue and PR templates", () => {
    const required = [
      "SECURITY.md",
      ".github/ISSUE_TEMPLATE/bug_report.yml",
      ".github/ISSUE_TEMPLATE/feature_request.yml",
      ".github/ISSUE_TEMPLATE/config.yml",
      ".github/pull_request_template.md",
    ];

    for (const path of required) {
      expect(existsSync(pathFromUi(path)), path).toBe(true);
    }
  });

  it("should warn about secrets and document error codes in the bug report", () => {
    const bugReport = read(".github/ISSUE_TEMPLATE/bug_report.yml");

    expect(bugReport).toContain("Error NNNNN");
    expect(bugReport).toContain("No pegues contraseñas, passphrases ni llaves privadas");
  });

  it("should link the security policy and the changelog from the README", () => {
    const readme = read("README.md");

    expect(readme).toContain("[SECURITY.md](SECURITY.md)");
    expect(readme).toContain("[CHANGELOG.md](CHANGELOG.md)");
  });

  it("should describe secret storage accurately in the changelog", () => {
    expect(read("CHANGELOG.md")).toContain(
      "Contraseñas en el keyring del SO solo si se marca «Recordar»; passphrases solo en memoria, borradas con zeroize; las llaves importadas se copian a la carpeta de datos de la app.",
    );
  });
});
