import aecNotice from "./aec3-license.md?raw";
import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowRight,
  ArrowUp,
  Check,
  Clock3,
  Eye,
  EyeOff,
  Keyboard,
  KeyRound,
  LoaderCircle,
  Monitor,
  Layers3,
  PanelsTopLeft,
  Power,
  Server,
  SlidersHorizontal,
  Settings2,
  ShieldCheck,
  UserRound,
  Volume2,
  VolumeX,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  blank,
  canType,
  validTab,
  stateTitle,
  type Tab,
  type Scene,
  audioStatus,
  serviceStatus,
  canChangeReview,
  usage,
  type View,
} from "./state";
import "./style.css";

const panels: [Tab, string, LucideIcon][] = [
  ["settings", "连接", Settings2],
  ["sources", "画面", Monitor],
  ["control", "控制", SlidersHorizontal],
  ["memory", "记忆", Layers3],
  ["history", "动态", Clock3],
  ["type", "文字", Keyboard],
];
const services = ["Qwen4", "MiniCPM-o", "GUI-Owl", "Paraformer"];
const native = isTauri();
type Source = { id: string; label: string };
function App() {
  const [compact, setCompact] = useState(false);
  const [tab, go] = useState<Tab>("settings");
  const [v, set] = useState<View>(blank);
  const [error, report] = useState("");
  const [busy, wait] = useState(false);
  const [see, reveal] = useState(false);
  const [remember, keep] = useState(false);
  const [text, edit] = useState("");
  const [sources, list] = useState<Source[]>([]);
  const host = useRef<HTMLInputElement>(null);
  const user = useRef<HTMLInputElement>(null),
    secret = useRef<HTMLInputElement>(null);
  const typing = useRef<HTMLInputElement>(null);
  const refresh = async () => {
    if (native) set(await invoke<View>("snapshot"));
  };
  const reset = () => {
    if (secret.current) secret.current.value = "";
    reveal(false);
    report("");
    edit("");
  };
  const close = () => {
    reset();
    if (native) void invoke("dismiss");
  };
  async function run(cmd: string, args?: Record<string, unknown>) {
    if (!native) return false;
    report("");
    wait(true);
    try {
      await invoke(cmd, args);
      await refresh();
      return true;
    } catch (e) {
      report(
        typeof e === "string" && e.length < 80 ? e : "请求失败，请检查连接",
      );
      return false;
    } finally {
      wait(false);
    }
  }
  useEffect(() => {
    if (!native) return;
    void refresh();
    const id = setInterval(() => void refresh(), 600);
    const sub = listen<string>("panel", ({ payload }) => {
      if (validTab(payload)) {
        reset();
        setCompact(payload === "history" || payload === "type");
        go(payload);
        if (payload === "type") setTimeout(() => typing.current?.focus(), 50);
      }
    });
    const blur = () => {
      if (secret.current) secret.current.value = "";
      reveal(false);
    };
    window.addEventListener("blur", blur);
    return () => {
      clearInterval(id);
      void sub.then((f) => f());
      window.removeEventListener("blur", blur);
    };
  }, []);
  useEffect(() => {
    report("");
    if (tab === "sources" && native)
      void invoke<Source[]>("sources").then(list);
    if (tab === "type") typing.current?.focus();
  }, [tab]);
  async function login(e: React.FormEvent) {
    e.preventDefault();
    const password = secret.current?.value ?? "";
    if (secret.current) secret.current.value = "";
    reveal(false);
    const connected = await run("login", {
      host: host.current?.value.trim() ?? "",
      user: user.current?.value.trim(),
      password,
      remember,
    });
    if (connected) close();
  }
  const m = v.metrics;
  const kv = usage(m, v);
  const quit = (
    <button
      type="button"
      className="quit"
      onClick={() => {
        if (native) void invoke("control", { action: "quit" });
      }}
    >
      <Power size={14} />
      退出程序
    </button>
  );
  const sourceList = sources.length
    ? sources
    : [{ id: "primary", label: "整个桌面 · 主显示器" }];
  return (
    <main
      data-popup={compact ? tab : undefined}
      onKeyDown={(e) => {
        if (e.key === "Escape") close();
      }}
      className="flex flex-col min-h-screen"
    >
      <header className="flex items-center gap-2.5">
        <span className="logo" aria-hidden>
          {[10, 18, 24, 14].map((n) => (
            <i key={n} style={{ height: n }} />
          ))}
        </span>
        <h1 className="font-semibold text-[21px] tracking-tight">Flowdive</h1>
        <span className={"state ml-auto " + (v.connected ? "live" : "")}>
          <i />
          {stateTitle(v)}
        </span>
        {quit}
        <button className="icon" onClick={close} aria-label="收起">
          <X size={18} />
        </button>
      </header>
      <nav className="grid grid-cols-6 gap-1">
        {panels.map(([t, name, Icon]) => (
          <button
            key={t}
            aria-current={tab === t ? "page" : undefined}
            onClick={() => {
              reset();
              go(t);
            }}
          >
            <Icon size={15} />
            {name}
          </button>
        ))}
      </nav>
      {compact && (
        <button
          className="icon popup-close"
          onClick={close}
          aria-label="关闭浮层"
        >
          <X size={17} />
        </button>
      )}
      <section className="flex-1">
        {tab === "settings" && (
          <>
            {!v.connected ? (
              <form onSubmit={login}>
                <h2>连接到工作站</h2>
                <p className="summary">
                  连接后，点击顶部 Flow 开始共享主显示器。
                </p>
                <label className="box">
                  <Server size={17} />
                  <input
                    aria-label="SSH 主机名"
                    ref={host}
                    autoComplete="off"
                    required={!v.configured}
                    placeholder={
                      v.configured
                        ? "使用本机已保存的主机名"
                        : "SSH 主机名（不含端口）"
                    }
                    maxLength={253}
                  />
                </label>
                <label className="box">
                  <UserRound size={17} />
                  <input
                    aria-label="用户名"
                    autoComplete="off"
                    ref={user}
                    required
                    placeholder="用户名"
                    maxLength={64}
                  />
                </label>
                <label className="box">
                  <KeyRound size={17} />
                  <input
                    aria-label="密码"
                    autoComplete="off"
                    ref={secret}
                    required={!remember}
                    type={see ? "text" : "password"}
                    placeholder={remember ? "已保存可留空" : "密码"}
                  />
                  <button
                    type="button"
                    className="icon"
                    onClick={() => reveal(!see)}
                    aria-label={see ? "隐藏密码" : "显示密码"}
                  >
                    {see ? <EyeOff size={17} /> : <Eye size={17} />}
                  </button>
                </label>
                <div className="flex items-center justify-between my-3 text-[12px]">
                  <label className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={remember}
                      onChange={(e) => keep(e.target.checked)}
                    />
                    保存在 Windows 凭据管理器
                  </label>
                  <button
                    type="button"
                    onClick={async () => {
                      if (!user.current?.value) return report("请先输入用户名");
                      const ok = await invoke<boolean>("forget", {
                        user: user.current.value,
                      });
                      report(ok ? "已移除本机凭据" : "没有可移除的凭据");
                    }}
                    disabled={!native}
                    className="link"
                  >
                    忘记密码
                  </button>
                </div>
                <button
                  disabled={busy || !native}
                  className="primary w-full"
                  type="submit"
                >
                  {busy ? (
                    <LoaderCircle className="animate-spin" size={17} />
                  ) : null}
                  {busy ? "正在验证主机…" : "连接工作站"}
                  <ArrowRight size={17} />
                </button>
                {!v.configured && (
                  <p className="warn">
                    {native
                      ? "首次连接后，主机名仅保存在这台电脑上。"
                      : "界面预览 · 连接仅在 Windows 客户端可用"}
                  </p>
                )}
              </form>
            ) : (
              <>
                <h2>服务连接</h2>
                <p className="summary">
                  {v.automation
                    ? "进入 Flow 后可用语音或文字下达操作指令。"
                    : "只读观察已开启，可在「控制」中切换。"}
                </p>
                <div className="services grid grid-cols-2 gap-2">
                  {services.map((name, i) => (
                    <div key={name}>
                      <span
                        className={"state " + (v.services[i] ? "live" : "")}
                      >
                        <i />
                        {name}
                      </span>
                      <small>{serviceStatus(v, i)}</small>
                    </div>
                  ))}
                </div>
                {!v.ready && (
                  <p className="warn">
                    {!v.hotkey
                      ? "F8 注册失败，请释放热键并重启，已禁止电脑操作。"
                      : "物理接管或截屏保护不可用，已禁止共享。"}
                  </p>
                )}
                <button
                  className="primary w-full mt-4"
                  disabled={busy || !v.ready}
                  onClick={() => void run("control", { action: "flow" })}
                >
                  {v.mode === "Flow" ? "停止共享" : "开始 Flow"}
                  <ArrowRight size={17} />
                </button>
                <button
                  className="link mt-3"
                  onClick={() => void run("control", { action: "logout" })}
                >
                  断开连接
                </button>
              </>
            )}
          </>
        )}
        {tab === "control" && (
          <>
            <h2>电脑操作</h2>
            <div className="pref first-pref flex items-center gap-3">
              <ShieldCheck size={18} />
              <div>
                {v.automation ? "允许在 Flow 中执行指令" : "只读观察"}
                <small>每轮最多 10 步、16 次规划与复查、90 秒</small>
              </div>
              <button
                aria-label="电脑操作"
                role="switch"
                aria-checked={v.automation}
                className="switch ml-auto"
                disabled={!native || busy}
                onClick={() =>
                  void run("settings", {
                    automation: !v.automation,
                    scene: v.scene,
                  })
                }
              >
                <i />
              </button>
            </div>
            <div className="review-setting flex items-center gap-3" data-skip={v.skip_review}>
              <div>
                临时免确认
                <small>{v.skip_review
                  ? "含发送、删除等敏感操作。停止 Flow 后恢复。"
                  : v.mode !== "Flow" || !v.automation
                    ? "开启 Flow 和电脑操作后可用，仅限本轮。"
                    : "开启后，发送、删除等操作也不会再询问。"}</small>
              </div>
              <button
                type="button"
                className="switch ml-auto"
                aria-label="临时免确认"
                role="switch"
                aria-checked={v.skip_review}
                disabled={!native || busy || !canChangeReview(v)}
                onClick={() => void run("temporary_review_mode", {
                  enabled: !v.skip_review, session: v.flow_session,
                })}
              ><i /></button>
            </div>
            <small className="takeover-note">移动鼠标或按键接管，F8 急停并停止共享。</small>
            <h2>音频场景</h2>
            <div className="scenes" role="group" aria-label="音频场景">
              {(
                [
                  ["auto", "自动"],
                  ["headset", "耳机全双工"],
                  ["speaker", "扬声器外放（回声消除）"],
                ] as [Scene, string][]
              ).map(([id, name]) => (
                <button
                  key={id}
                  aria-pressed={v.scene === id}
                  disabled={!native || busy}
                  onClick={() =>
                    void run("settings", {
                      automation: v.automation,
                      scene: id,
                    })
                  }
                >
                  {name}
                </button>
              ))}
            </div>
            <small role="status">{audioStatus(v)}</small>
            <details className="license">
              <summary>回声消除组件许可</summary>
              <pre>{aecNotice}</pre>
            </details>
            <div className="pref flex items-center gap-3">
              {v.default_replies ? (
                <Volume2 size={18} />
              ) : (
                <VolumeX size={18} />
              )}
              <div>
                默认语音回答<small>下次启动生效，本次请点悬浮条扬声器</small>
              </div>
              <button
                role="switch"
                aria-checked={v.default_replies}
                aria-label="默认语音回答"
                disabled={!native}
                onClick={() =>
                  void run("preference", { enabled: !v.default_replies })
                }
                className="switch ml-auto"
              >
                <i />
              </button>
            </div>
          </>
        )}
        {tab === "memory" && (
          <div className="memory">
            <div className="flex items-center justify-between">
              <h2>会话与记忆</h2>
              <span className={"state " + (m.connected ? "live" : "")}>
                <i />
                {m.connected ? (v.mic ? "语音已连接" : "麦克风暂停") : v.mic ? "连接中" : "未连接"}
              </span>
            </div>
            <div className="context">
              <div className="flex justify-between">
                <strong>MiniCPM 上下文{v.connected && !v.ctx_configured && "（默认）"}</strong>
                <span>{kv.text}{kv.percent != null && " · " + kv.percent + "%"}</span>
              </div>
              <progress aria-label="上下文占用" data-high={kv.high}
                max={v.mini_ctx} value={m.kv_cache_length ?? 0} />
              <div className="flex justify-between">
                <span>最近画面 {m.vision_tokens ?? "—"} tokens · {m.vision_slices ?? "—"} 切片</span>
                <span>{kv.high ? "等待空闲换窗" : "换窗阈值 " + v.rollover_at}</span>
              </div>
            </div>
            <dl>
              <dt>Session ID</dt><dd title={m.session_id}>{m.session_id || "—"}</dd>
              <dt>语音队列</dt>
              <dd className={m.audio_dropped_chunks ? "loss" : ""}>
                {m.audio_queued} / 8 块 · 累计丢弃 {m.audio_dropped_chunks} 块
              </dd>
              <dt>重连次数</dt>
              <dd>{m.reconnects} 次 · {m.last_reconnect_reason || "暂无重连"}</dd>
              <dt>本机记忆</dt>
              <dd>#{v.memory_id} · 最近 {v.turns} / 10 轮</dd>
              <dt>当前目标</dt><dd className="goal">{v.goal || "等待明确任务"}</dd>
            </dl>
            <button type="button" className="new-task"
              disabled={!native || busy || v.mode !== "Flow"}
              onClick={() => { edit(""); void run("control", { action: "clear_memory" }); }}>
              新任务 / 清空记忆
            </button>
            <small>清空会中止操作并重置语音会话。重连会发送简短摘要，服务端可能记录内容，请勿口述或输入凭据。</small>
          </div>
        )}
        {tab === "sources" && (
          <>
            <h2>共享画面</h2>
            <p className="summary">
              Flow
              会持续共享所选来源。共享整个显示器时，切换窗口也会传输新画面，请留意隐私。
            </p>
            <div className="source-list">
              {sourceList.map((s) => (
                <button
                  key={s.id}
                  disabled={busy || !native}
                  className="choice"
                  aria-pressed={s.id === v.scope}
                  onClick={() => void run("select_source", { id: s.id })}
                >
                  {s.id.startsWith("w") ? (
                    <PanelsTopLeft size={18} />
                  ) : (
                    <Monitor size={18} />
                  )}
                  <span className="truncate">{s.label}</span>
                  {s.id === v.scope && <Check className="ml-auto" size={17} />}
                </button>
              ))}
            </div>
            <button
              className="link mt-4"
              disabled={!native}
              onClick={() => void invoke<Source[]>("sources").then(list)}
            >
              刷新窗口列表
            </button>
          </>
        )}
        {tab === "history" && (
          <>
            <div className="flex items-center gap-3">
              <h2>最近动态</h2>
              {compact && quit}
            </div>
            <p className="summary">
              本次共享已取样 {v.count} 帧，停止后清空记录。
            </p>
            <ol>
              {(v.history.length ? v.history : [v.status]).map((s, i) => (
                <li key={i}>{s}</li>
              ))}
            </ol>
          </>
        )}
        {tab === "type" && (
          <>
            <h2>文字指令与提问</h2>
            <p className="summary">支持中文输入，按 Enter 发送。</p>
            <form
              className="box"
              onSubmit={async (e) => {
                e.preventDefault();
                if (canType(v, text) && (await run("type_line", { text })))
                  close();
              }}
            >
              <input
                ref={typing}
                aria-label="文字输入"
                autoComplete="off"
                value={text}
                onChange={(e) => edit(e.target.value)}
                placeholder={
                  v.automation
                    ? "描述任务或询问当前画面"
                    : "询问当前画面 · 只读"
                }
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing && e.key === "Enter")
                    e.stopPropagation();
                }}
              />
              <button
                aria-label="发送"
                className="send"
                disabled={busy || !canType(v, text)}
              >
                <ArrowUp size={16} />
              </button>
            </form>
            {v.mode === "Waiting" && <p className="warn">请先开启 Flow。</p>}
          </>
        )}
        {error && (
          <p className="warn" role="alert">
            {error}
          </p>
        )}
      </section>
      <footer className="flex items-center gap-1.5">
        <ShieldCheck size={14} />
        {v.skip_review ? "本轮免确认" : v.automation ? "需明确指令" : "只读观察"} <span>·</span> F8 急停
        <span className="ml-auto">v0.3.0 α4</span>
      </footer>
    </main>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
