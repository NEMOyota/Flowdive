import { describe, it, expect } from "vitest";
import { blank, canType, validTab, stateTitle } from "./state";
describe("native surface", () => {
  const flow = {
    ...blank,
    mode: "Flow" as const,
    ready: true,
    connected: true,
  };
  it("has no browser-only execution path", () =>
    expect(canType(blank, "继续")).toBe(false));
  it("permits normal Chinese with no prefix", () =>
    expect(canType(flow, "当前页面有什么？")).toBe(true));
  it("checks bytes and one-line constraints", () => {
    for (const text of [" ", "多\n行", "一".repeat(1500)])
      expect(canType(flow, text)).toBe(false);
  });
  it("separates connection from capture", () =>
    expect(stateTitle({ ...flow, mode: "Waiting" })).toBe("已连接"));
  it("ignores unknown navigation", () =>
    expect(validTab("execute")).toBe(false));
});
