import { describe, it, expect } from "vitest";
import { audioStatus, blank, canType, validTab, stateTitle } from "./state";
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
describe("safety indicators", () => {
  const live = {
    ...blank,
    mode: "Flow" as const,
    mic: true,
    connected: true,
    ready: true,
  };
  it("distinguishes observation from executing", () => {
    expect(stateTitle({ ...live, automation: false })).toBe("只读观察");
    expect(stateTitle(live)).toBe("等待指令");
    expect(stateTitle({ ...live, busy: true })).toBe("执行中");
    expect(validTab("control")).toBe(true);
  });
  it("does not claim AEC is active in standby, headset or silent mode", () => {
    expect(audioStatus(blank)).toContain("开启 Flow");
    const diag = { ...blank.diag, scene: "headset" as const };
    expect(audioStatus({ ...live, diag })).toContain("AEC 关闭");
    expect(audioStatus({ ...live, diag, replies: false })).toContain("仅转写");
  });
  it("shows suppression and double talk separately", () => {
    const diag = {
      ...blank.diag,
      scene: "speaker" as const,
      aec: true,
      reference: true,
      suppressed: true,
      delay_ms: 70,
    };
    expect(audioStatus({ ...live, diag })).toContain("70 ms · 回声抑制");
    expect(
      audioStatus({
        ...live,
        diag: { ...diag, suppressed: false, double_talk: true },
      }),
    ).toContain("双讲打断");
  });
});

import { usage } from "./state";
describe("session diagnostics", () => {
  it("keeps missing metrics distinct from zero", () => {
    expect(validTab("memory")).toBe(true);
    expect(usage(blank.metrics).percent).toBeNull();
    expect(usage({ ...blank.metrics, kv_cache_length: 0 }).percent).toBe(0);
  });
  it("reports the actual high watermark before rounding", () => {
    expect(usage({ ...blank.metrics, kv_cache_length: 6199 }).high).toBe(false);
    expect(usage({ ...blank.metrics, kv_cache_length: 6200 })).toEqual({
      text: "6200 / 8192", percent: 76, high: true,
    });
  });
});
