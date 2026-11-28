/// <reference types="vite/client" />
import { describe, expect, it } from "vitest";

interface CatchBlock {
  file: string;
  line: number;
  body: string;
}

function isIdentifierChar(ch: string | undefined): boolean {
  return ch !== undefined && /[a-zA-Z0-9_$]/.test(ch);
}

function findCatchBlocks(file: string, src: string): CatchBlock[] {
  const blocks: CatchBlock[] = [];
  let i = 0;
  while (i < src.length) {
    const idx = src.indexOf("catch", i);
    if (idx === -1) break;
    const before = idx > 0 ? src[idx - 1] : undefined;
    const after = src[idx + 5];
    if (isIdentifierChar(before) || isIdentifierChar(after)) {
      i = idx + 1;
      continue;
    }
    let j = idx + 5;
    while (j < src.length && /\s/.test(src[j] ?? "")) j++;
    if (src[j] === "(") {
      let depth = 1;
      j++;
      while (j < src.length && depth > 0) {
        if (src[j] === "(") depth++;
        else if (src[j] === ")") depth--;
        j++;
      }
      while (j < src.length && /\s/.test(src[j] ?? "")) j++;
    }
    if (src[j] !== "{") {
      i = idx + 1;
      continue;
    }
    let depth = 0;
    const start = j;
    let end = j;
    for (; j < src.length; j++) {
      if (src[j] === "{") depth++;
      else if (src[j] === "}") {
        depth--;
        if (depth === 0) {
          end = j;
          break;
        }
      }
    }
    const body = src.slice(start, end + 1);
    const line = src.slice(0, idx).split("\n").length;
    blocks.push({ file, line, body });
    i = end + 1;
  }
  return blocks;
}

const modules = import.meta.glob<string>(["../**/*.ts", "../**/*.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

describe("UI log rule guard [T-50f]", () => {
  it("should have logUiError or log-exempt in every catch block", () => {
    const violations: string[] = [];
    for (const [file, src] of Object.entries(modules as Record<string,string>)) {
      if (/\.test\.[tj]sx?$/.test(file)) continue;
      for (const block of findCatchBlocks(file, src)) {
        const hasLog = block.body.includes("logUiError(") || block.body.includes("// log-exempt:");
        if (!hasLog) {
          violations.push(
            `${file}:${block.line}: catch sin logUiError; añade logUiError(...) o // log-exempt: <motivo>`,
          );
        }
      }
    }

    expect(violations, violations.join("\n")).toEqual([]);
  });
});
