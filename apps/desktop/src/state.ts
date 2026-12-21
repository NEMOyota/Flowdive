export type Tab = "settings" | "sources" | "history" | "type";
export type View = {
  mode: "Waiting" | "Flow";
  mic: boolean;
  replies: boolean;
  ready: boolean;
  scope: string;
  connected: boolean;
  configured: boolean;
  services: boolean[];
  status: string;
  history: string[];
  count: number;
  default_replies: boolean;
};
export const blank: View = {
  mode: "Waiting",
  mic: false,
  replies: true,
  ready: false,
  scope: "primary",
  connected: false,
  configured: false,
  services: [false, false, false, false],
  status: "等待连接",
  history: [],
  count: 0,
  default_replies: true,
};
export const canType = (v: View, text: string) =>
  v.mode === "Flow" &&
  v.connected &&
  v.ready &&
  text.trim().length > 0 &&
  !/[\u0000-\u001f\u007f]/.test(text) &&
  new TextEncoder().encode(text).length <= 4096;
export const tabs: Tab[] = ["settings", "sources", "history", "type"];
export const stateTitle = (v: View) =>
  v.mode === "Flow" ? "观察中" : v.connected ? "已连接" : "等待连接";
export const validTab = (t: string): t is Tab => tabs.includes(t as Tab);
