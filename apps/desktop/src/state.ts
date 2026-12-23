export type Scene = "auto" | "headset" | "speaker";
export type Tab =
  "memory" | "control" | "settings" | "sources" | "history" | "type";
export type Metrics = {
  session_id: string;
  connected: boolean;
  kv_cache_length: number | null;
  vision_tokens: number | null;
  vision_slices: number | null;
  audio_queued: number;
  audio_dropped_chunks: number;
  reconnects: number;
  last_reconnect_reason: string;
};
export type View = {
  metrics: Metrics;
  mini_ctx: number;
  ctx_configured: boolean;
  rollover_at: number;
  owl_ctx: number | null;
  planner_ctx: number | null;
  memory_id: number;
  goal: string;
  turns: number;
  mode: "Waiting" | "Flow";
  mic: boolean;
  replies: boolean;
  ready: boolean;
  hotkey: boolean;
  scope: string;
  window_bound: boolean;
  connected: boolean;
  local: boolean;
  configured: boolean;
  services: boolean[];
  status: string;
  history: string[];
  count: number;
  duplex: boolean;
  transcript: string;
  asr_pending: number;
  automation: boolean;
  flow_session: number;
  skip_review: boolean;
  busy: boolean;
  scene: Scene;
  diag: {
    scene: Scene;
    aec: boolean;
    reference: boolean;
    suppressed: boolean;
    double_talk: boolean;
    delay_ms: number;
  };
};
export const blank: View = {
  mini_ctx: 8192,
  ctx_configured: false,
  rollover_at: 6200,
  owl_ctx: null,
  planner_ctx: null,
  memory_id: 0,
  turns: 0,
  goal: "",
  metrics: {
    session_id: "",
    connected: false,
    kv_cache_length: null,
    vision_tokens: null,
    vision_slices: null,
    audio_queued: 0,
    audio_dropped_chunks: 0,
    reconnects: 0,
    last_reconnect_reason: "",
  },
  mode: "Waiting",
  mic: false,
  replies: false,
  ready: false,
  hotkey: false,
  scope: "primary",
  window_bound: false,
  connected: false,
  local: true,
  configured: false,
  services: [false, false, false, false],
  status: "请选择练习窗口",
  history: [],
  count: 0,
  duplex: false,
  transcript: "",
  asr_pending: 0,
  automation: true,
  flow_session: 0,
  skip_review: false,
  busy: false,
  scene: "auto",
  diag: {
    scene: "auto",
    aec: false,
    reference: false,
    suppressed: false,
    double_talk: false,
    delay_ms: 0,
  },
};
export const hasTarget = (v: View) =>
  v.scope.startsWith("w")
    ? v.window_bound && (v.local || v.connected)
    : v.connected;
export const canStart = (v: View) =>
  v.mode === "Waiting" && v.ready && !v.busy && hasTarget(v);
export const canType = (v: View, text: string) =>
  v.mode === "Flow" &&
  hasTarget(v) &&
  (v.connected || v.automation) &&
  v.ready &&
  text.trim().length > 0 &&
  !/[\u0000-\u001f\u007f]/.test(text) &&
  new TextEncoder().encode(text).length <= 4096;
export const tabs: Tab[] = [
  "settings",
  "sources",
  "control",
  "memory",
  "history",
  "type",
];
export const stateTitle = (v: View) =>
  v.mode === "Flow"
    ? v.busy
      ? "执行中"
      : v.automation
        ? "等待指令"
        : v.local
          ? v.mic
            ? "仅转写"
            : "操作已关"
          : "只读观察"
    : v.connected
      ? "已连接"
      : v.window_bound
        ? "窗口已选"
        : "本机待命";
export const validTab = (t: string): t is Tab => tabs.includes(t as Tab);
export function audioStatus(v: View) {
  if (v.mode !== "Flow" || !v.mic) return "开启 Flow 和麦克风后显示实时状态";
  if (!v.duplex) {
    const engine = v.local ? "Windows 本机" : "Paraformer";
    return (
      engine + (v.asr_pending > 0 ? " · 正在转写" : " · 仅识别，不播放回答")
    );
  }
  const d = v.diag;
  if (d.scene === "auto") return "正在初始化音频…";
  const name = d.scene === "headset" ? "耳机" : "外放";
  if (!v.replies) return name + " · 静音操作 · 本机不播放，语音会话继续";
  if (!d.aec) return name + " · AEC 关闭";
  return [
    "外放 · AEC 已开启",
    d.reference ? "参考 " + d.delay_ms + " ms" : "等待播放",
    d.double_talk ? "双讲打断" : d.suppressed ? "回声抑制" : "监听中",
  ].join(" · ");
}

export function usage(
  m: Metrics,
  window: Pick<View, "mini_ctx" | "rollover_at"> = blank,
) {
  const length = m.kv_cache_length;
  return {
    text: length == null ? "等待读数" : length + " / " + window.mini_ctx,
    percent:
      length == null ? null : Math.round((length / window.mini_ctx) * 100),
    high: length != null && length >= window.rollover_at,
  };
}

export function serviceStatus(v: View, index: number) {
  if (!v.services[index]) return "不可用";
  if (index === 1 && !v.ctx_configured) return "在线 · 默认 8K";
  const ctx = [v.planner_ctx, v.mini_ctx, v.owl_ctx][index];
  if (!ctx) return "在线";
  const size = ctx % 1024 === 0 ? ctx / 1024 + "K" : String(ctx);
  return "在线 · " + size + " 上下文";
}

export const canChangeReview = (v: View) =>
  hasTarget(v) &&
  v.mode === "Flow" &&
  v.automation &&
  (v.skip_review || (v.ready && !v.busy));
