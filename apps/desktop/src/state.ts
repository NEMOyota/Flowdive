export type Scene = "auto" | "headset" | "speaker";
export type Tab = "control" | "settings" | "sources" | "history" | "type";
export type View = {
  mode: "Waiting" | "Flow";
  mic: boolean;
  replies: boolean;
  ready: boolean;
  hotkey: boolean;
  scope: string;
  connected: boolean;
  configured: boolean;
  services: boolean[];
  status: string;
  history: string[];
  count: number;
  default_replies: boolean;
  automation: boolean;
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
  mode: "Waiting",
  mic: false,
  replies: true,
  ready: false,
  hotkey: false,
  scope: "primary",
  connected: false,
  configured: false,
  services: [false, false, false, false],
  status: "等待连接",
  history: [],
  count: 0,
  default_replies: true,
  automation: true,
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
export const canType = (v: View, text: string) =>
  v.mode === "Flow" &&
  v.connected &&
  v.ready &&
  text.trim().length > 0 &&
  !/[\u0000-\u001f\u007f]/.test(text) &&
  new TextEncoder().encode(text).length <= 4096;
export const tabs: Tab[] = [
  "settings",
  "sources",
  "control",
  "history",
  "type",
];
export const stateTitle = (v: View) =>
  v.mode === "Flow"
    ? v.busy
      ? "执行中"
      : v.automation
        ? "等待指令"
        : "只读观察"
    : v.connected
      ? "已连接"
      : "等待连接";
export const validTab = (t: string): t is Tab => tabs.includes(t as Tab);
export function audioStatus(v: View) {
  if (v.mode !== "Flow" || !v.mic) return "开启 Flow 和麦克风后显示实时状态";
  const d = v.diag;
  if (d.scene === "auto") return "正在初始化音频…";
  const name = d.scene === "headset" ? "耳机" : "外放";
  if (!v.replies) return name + " · 静音操作 · 仅转写";
  if (!d.aec) return name + " · AEC 关闭";
  return [
    "外放 · AEC 已开启",
    d.reference ? "参考 " + d.delay_ms + " ms" : "等待播放",
    d.double_talk ? "双讲打断" : d.suppressed ? "回声抑制" : "监听中",
  ].join(" · ");
}
