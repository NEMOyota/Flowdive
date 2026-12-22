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
    expect(audioStatus({ ...live, diag, replies: false })).toContain("本机不播放，语音会话继续");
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

import { serviceStatus, usage } from "./state";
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

describe("server context sizes", () => {
  const v = { ...blank, services: [true,true,true,true], mini_ctx: 24576,
    ctx_configured: true, rollover_at: 18432, owl_ctx: 32768 };
  it("uses the live window size and exact threshold", () => {
    const read = (n: number) => usage({ ...blank.metrics, kv_cache_length: n }, v);
    expect(read(6200)).toEqual({text:"6200 / 24576", percent:25, high:false});
    expect(read(18431).high).toBe(false);
    expect(read(18432)).toEqual({text:"18432 / 24576", percent:75, high:true});
  });
  it("distinguishes configured capacities, legacy fallback and missing metadata", () => {
    expect(serviceStatus(v, 1)).toBe("在线 · 24K 上下文");
    expect(serviceStatus(v, 2)).toBe("在线 · 32K 上下文");
    expect(serviceStatus({ ...blank, services:v.services }, 1)).toBe("在线 · 默认 8K");
    expect(serviceStatus({ ...v, owl_ctx:null }, 2)).toBe("在线");
    expect(serviceStatus(blank, 2)).toBe("不可用");
  });
});

import { canChangeReview } from "./state";
describe("temporary review mode", () => {
  const flow = { ...blank, connected: true, ready: true, mode: "Flow" as const };
  it("requires an active, available controller", () => {
    expect(canChangeReview(blank)).toBe(false);
    expect(canChangeReview(flow)).toBe(true);
    expect(canChangeReview({ ...flow, automation: false })).toBe(false);
    expect(canChangeReview({ ...flow, ready: false })).toBe(false);
    expect(canChangeReview({ ...flow, mode: "Waiting" })).toBe(false);
  });
  it("can restore review mid-task but cannot skip a pending review", () => {
    expect(canChangeReview({ ...flow, busy: true })).toBe(false);
    expect(canChangeReview({ ...flow, busy: true, skip_review: true })).toBe(true);
  });
});
