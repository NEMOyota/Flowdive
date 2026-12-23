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
  ExternalLink,
  Home,
  Mic,
  MicOff,
  MousePointer2,
  RefreshCw,
  Square,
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
  canStart,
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
  ["settings", "主页", Home],
  ["sources", "窗口", Monitor],
  ["control", "控制", SlidersHorizontal],
  ["memory", "记忆", Layers3],
  ["history", "动态", Clock3],
  ["type", "文字", Keyboard],
];
const examples = ["点击蓝色按钮", "点击练习姓名框并输入「小雨」", "新建标签页"];
const services = ["Qwen4", "MiniCPM-o", "GUI-Owl", "Paraformer"];
const native = isTauri();
type Source = { id: string; label: string };
function App() {
  const [remote, setRemote] = useState(false);
  const [compact, setCompact] = useState(false);
  const [tab, go] = useState<Tab>("settings");
  const [snapshot, set] = useState<View | null | undefined>(undefined);
  const v = snapshot ?? blank;
  const [error, report] = useState("");
  const [busy, wait] = useState(false);
  const [see, reveal] = useState(false);
  const [remember, keep] = useState(false);
  const [draft, setDraft] = useState({ session: 0, text: "" });
  const text = draft.session === v.flow_session ? draft.text : "";
  const edit = (value: string) =>
    setDraft({ session: v.flow_session, text: value });
  const snapshotSeq = useRef(0);
  const appliedSnapshot = useRef(0);
  const sourcesSeq = useRef(0);
  const [sources, list] = useState<Source[]>([]);
  const host = useRef<HTMLInputElement>(null);
  const user = useRef<HTMLInputElement>(null),
    secret = useRef<HTMLInputElement>(null);
  const typing = useRef<HTMLInputElement>(null);
  const refresh = async () => {
    if (!native) return;
    const id = ++snapshotSeq.current;
    try {
      const view = await invoke<View>("snapshot");
      if (id > appliedSnapshot.current) {
        appliedSnapshot.current = id;
        set(view);
      }
    } catch {
      if (id > appliedSnapshot.current) {
        appliedSnapshot.current = id;
        set(null);
      }
    }
  };
  const refreshSources = async () => {
    if (!native) return;
    const id = ++sourcesSeq.current;
    try {
      const entries = await invoke<Source[]>("sources");
      if (id === sourcesSeq.current) list(entries);
    } catch {
      if (id === sourcesSeq.current) report("无法读取可用窗口，请重试");
    }
  };
  const openPractice = async () => {
    if (await run("practice")) {
      go("sources");
      setTimeout(() => void refreshSources(), 1200);
    }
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
        if (payload === "sources") void refreshSources();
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
    if (tab === "sources") void refreshSources();
    if (tab === "type") typing.current?.focus();
  }, [tab]);
  useEffect(() => {
    setDraft((old) =>
      old.session === v.flow_session
        ? old
        : { session: v.flow_session, text: "" },
    );
  }, [v.flow_session]);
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
    if (connected) {
      setRemote(false);
      reset();
    }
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
  // The empty preview model has no OS state. Don't flash an F8 error or
  // expose action controls while the first native status request is pending.
  if (native && !snapshot) {
    return (
      <main className="flex flex-col min-h-screen">
        <header className="flex items-center justify-between">
          <h1 className="font-semibold text-[21px] tracking-tight">Flowdive</h1>
          {quit}
        </header>
        <section
          role="status"
          className="flex flex-1 flex-col items-center justify-center gap-3"
        >
          <LoaderCircle className="animate-spin" size={24} />
          <p className="summary">
            {snapshot === null
              ? "暂时无法读取本机状态，正在重试…"
              : "正在检查 F8 和接管保护…"}
          </p>
          {snapshot === null && (
            <button
              className="primary stop-flow"
              onClick={() => void invoke("control", { action: "stop" })}
            >
              停止 Flow
            </button>
          )}
        </section>
      </main>
    );
  }
  const active = v.mode === "Flow";
  const sourceList = v.local
    ? sources.filter((s) => s.id.startsWith("w"))
    : sources;
  const targetLabel = sourceList.find((s) => s.id === v.scope)?.label;
  const protection = native && !v.ready && (
    <p className="warn" role="alert">
      {!v.hotkey
        ? "F8 注册失败，请退出其他占用程序并重启。"
        : "接管保护或截屏保护不可用，无法开启 Flow。"}
    </p>
  );
  const startStop = (
    <button
      className={"primary w-full " + (active ? "stop-flow" : "")}
      disabled={!native || busy || (!active && !canStart(v))}
      onClick={async () => {
        if (active) {
          await run("control", { action: "end" });
          return;
        }
        if (
          await run("start_flow", { session: v.flow_session, local: v.local })
        )
          close();
      }}
    >
      {active ? (
        <>
          <Square size={13} fill="currentColor" />
          停止 Flow
        </>
      ) : (
        <>
          {v.local ? "开启本机 Flow" : "开启共享 Flow"}
          <ArrowRight size={16} />
        </>
      )}
    </button>
  );
  return (
    <main
      data-popup={compact ? tab : undefined}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing) close();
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
        <span
          className={"state ml-auto " + (v.connected || active ? "live" : "")}
        >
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
            {!v.connected && !active && (
              <div className="route" role="group" aria-label="运行方式">
                <button
                  aria-pressed={!remote}
                  disabled={busy}
                  onClick={() => {
                    reset();
                    setRemote(false);
                  }}
                >
                  <Monitor size={15} />
                  本机操作
                </button>
                <button
                  aria-pressed={remote}
                  disabled={busy}
                  onClick={() => {
                    reset();
                    setRemote(true);
                  }}
                >
                  <Server size={15} />
                  连接工作站
                </button>
              </div>
            )}
            {v.local && (!remote || active) ? (
              <div className="local-home">
                <h2>{active ? "本机 Flow 已开启" : "操作一个 Windows 窗口"}</h2>
                {protection || (
                  <p className="summary">
                    {active
                      ? "把选定窗口放到前台，从悬浮条输入指令或开启麦克风。"
                      : "无需登录或截屏。只在选定窗口位于前台时执行指令。"}
                  </p>
                )}
                {v.window_bound && (
                  <button
                    className="target"
                    onClick={() => go("sources")}
                    disabled={busy}
                  >
                    <PanelsTopLeft size={18} />
                    <span className="truncate">
                      {targetLabel || "已绑定单个窗口"}
                    </span>
                    <span>更换</span>
                  </button>
                )}
                {!active && !v.window_bound ? (
                  <button
                    className="primary w-full"
                    disabled={busy || !native}
                    onClick={() => go("sources")}
                  >
                    选择窗口 <ArrowRight size={16} />
                  </button>
                ) : (
                  startStop
                )}
                <div className="quick">
                  <div className="flex items-center justify-between gap-2">
                    <h3>
                      <MousePointer2 size={16} />
                      试试这些指令
                    </h3>
                    {!active && (
                      <button
                        className="link"
                        disabled={!native || busy}
                        onClick={openPractice}
                      >
                        打开练习页 <ExternalLink size={13} />
                      </button>
                    )}
                  </div>
                  <div className="prompts">
                    {examples.map((s, i) => (
                      <div key={s}>
                        <span>{s}</span>
                        <small>{["单击", "中文输入", "浏览器"][i]}</small>
                      </div>
                    ))}
                  </div>
                  <small>
                    {active
                      ? v.status
                      : "开启后点悬浮条键盘输入，核对目标再确认。"}
                  </small>
                </div>
                {!native && (
                  <p className="warn">
                    界面预览 · 请在 Windows 客户端使用本机操作
                  </p>
                )}
              </div>
            ) : !v.connected ? (
              <form onSubmit={login}>
                <h2>连接到工作站</h2>
                <p className="summary">
                  通过 SSH 使用视觉模型。连接后可选择要共享的画面。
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
                  {active
                    ? v.automation
                      ? "正在共享所选画面。可发出指令，F8 停止。"
                      : "正在只读共享。F8 停止共享和语音。"
                    : "开启后会向工作站共享所选画面，请先检查范围。"}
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
                {protection}
                <button
                  className="target"
                  disabled={busy}
                  onClick={() => go("sources")}
                >
                  <Monitor size={17} />
                  <span className="truncate">
                    {targetLabel ||
                      (v.scope.startsWith("w") ? "所选窗口" : "整个主显示器")}
                  </span>
                  <span>更换</span>
                </button>
                {startStop}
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
                {v.automation
                  ? "允许在 Flow 中执行指令"
                  : v.local
                    ? "仅转写语音"
                    : "只读观察"}
                <small>
                  {v.local
                    ? v.automation
                      ? "按控件名称定位，默认逐步确认"
                      : "需要识别时，请在下方开启麦克风"
                    : "每轮最多 10 步、16 次规划与复查、90 秒"}
                </small>
              </div>
              <button
                aria-label="电脑操作"
                role="switch"
                aria-checked={v.automation}
                className="switch ml-auto"
                disabled={!native || busy}
                onClick={() =>
                  void run("settings", {
                    session: v.flow_session,
                    automation: !v.automation,
                    scene: v.scene,
                  })
                }
              >
                <i />
              </button>
            </div>
            <div
              className="review-setting flex items-center gap-3"
              data-skip={v.skip_review}
            >
              <div>
                临时免确认
                <small>
                  {v.skip_review
                    ? "含发送、删除等操作。切换目标或停止后恢复。"
                    : v.mode !== "Flow" || !v.automation
                      ? "开启 Flow 和电脑操作后可用，仅限本轮。"
                      : "开启后，发送、删除等操作也不会再询问。"}
                </small>
              </div>
              <button
                type="button"
                className="switch ml-auto"
                aria-label="临时免确认"
                role="switch"
                aria-checked={v.skip_review}
                disabled={!native || busy || !canChangeReview(v)}
                onClick={() =>
                  void run("temporary_review_mode", {
                    enabled: !v.skip_review,
                    session: v.flow_session,
                  })
                }
              >
                <i />
              </button>
            </div>
            <small className="takeover-note">
              移动鼠标或按键接管，F8 急停并结束 Flow。
            </small>
            <h2>语音识别</h2>
            <div className="pref mic-pref flex items-center gap-3">
              {v.mic ? <Mic size={18} /> : <MicOff size={18} />}
              <div>
                {v.duplex
                  ? "工作站陪看"
                  : v.local
                    ? "Windows 本机识别"
                    : "Paraformer 指令识别"}
                <small>
                  {v.mic
                    ? audioStatus(v)
                    : v.local
                      ? "麦克风默认关闭，语音留在这台电脑。"
                      : v.duplex
                        ? "语音和关键帧将发给实时陪看服务。"
                        : "仅上传分段语音进行识别，不播放回答。"}
                </small>
              </div>
              <button
                role="switch"
                aria-label="麦克风"
                aria-checked={v.mic}
                className="switch ml-auto"
                disabled={!native || busy || !active}
                onClick={() =>
                  void run("audio_mode", {
                    input: true,
                    enabled: !v.mic,
                    session: v.flow_session,
                  })
                }
              >
                <i />
              </button>
            </div>
            <small className="takeover-note">
              {v.automation
                ? "开启麦克风后，明确的语音指令也能发起操作。"
                : "电脑操作已关闭，语音不会触发按键或点击。"}
            </small>
            {v.transcript && (
              <p className="transcript">最近识别　{v.transcript}</p>
            )}
            {v.connected && (
              <details className="advanced">
                <summary>实时陪看与回声消除</summary>
                <div className="pref flex items-center gap-3">
                  {v.duplex ? <Volume2 size={18} /> : <VolumeX size={18} />}
                  <div>
                    本轮启用实时陪看
                    <small>
                      开启 Flow、关闭麦克风后可切换。启用后即使静音，也会向
                      MiniCPM 传声音和关键帧。
                    </small>
                  </div>
                  <button
                    role="switch"
                    aria-label="实时陪看"
                    aria-checked={v.duplex}
                    disabled={!native || !active || busy || v.busy || v.mic}
                    onClick={() =>
                      void run("companion_mode", {
                        enabled: !v.duplex,
                        session: v.flow_session,
                      })
                    }
                    className="switch ml-auto"
                  >
                    <i />
                  </button>
                </div>
                {v.duplex && (
                  <>
                    <div className="scenes" role="group" aria-label="音频场景">
                      {(
                        [
                          ["auto", "自动"],
                          ["headset", "耳机"],
                          ["speaker", "外放回声消除"],
                        ] as [Scene, string][]
                      ).map(([id, name]) => (
                        <button
                          key={id}
                          aria-pressed={v.scene === id}
                          disabled={!native || busy}
                          onClick={() =>
                            void run("settings", {
                              session: v.flow_session,
                              automation: v.automation,
                              scene: id,
                            })
                          }
                        >
                          {name}
                        </button>
                      ))}
                    </div>
                    <button
                      className="link"
                      disabled={busy || !native}
                      onClick={() =>
                        void run("audio_mode", {
                          input: false,
                          enabled: !v.replies,
                          session: v.flow_session,
                        })
                      }
                    >
                      {v.replies ? "静音" : "恢复语音回答"}
                    </button>
                  </>
                )}
                <details className="license">
                  <summary>回声消除组件许可</summary>
                  <pre>{aecNotice}</pre>
                </details>
              </details>
            )}
          </>
        )}
        {tab === "memory" && (
          <div className="memory">
            <div className="flex items-center justify-between">
              <h2>会话与记忆</h2>
              <span className={"state " + (v.mic ? "live" : "")}>
                <i />
                {v.mic ? (v.duplex ? "实时陪看" : "语音识别中") : "麦克风关闭"}
              </span>
            </div>
            {!v.duplex ? (
              <div className="memory-info">
                <strong>{v.local ? "本机窗口操作" : "工作站视觉操作"}</strong>
                <small>
                  {v.local
                    ? "控件信息只在本机处理，指令记录在停止 Flow 后清除。"
                    : "保持语音识别模式，未开启实时陪看。"}
                </small>
              </div>
            ) : (
              <div className="context">
                <div className="flex justify-between">
                  <strong>
                    MiniCPM 上下文
                    {v.connected && !v.ctx_configured && "（默认）"}
                  </strong>
                  <span>
                    {kv.text}
                    {kv.percent != null && " · " + kv.percent + "%"}
                  </span>
                </div>
                <progress
                  aria-label="上下文占用"
                  data-high={kv.high}
                  max={v.mini_ctx}
                  value={m.kv_cache_length ?? 0}
                />
                <div className="flex justify-between">
                  <span>
                    最近画面 {m.vision_tokens ?? "—"} tokens ·{" "}
                    {m.vision_slices ?? "—"} 切片
                  </span>
                  <span>
                    {kv.high ? "等待空闲换窗" : "换窗阈值 " + v.rollover_at}
                  </span>
                </div>
              </div>
            )}
            <dl>
              {v.duplex && (
                <>
                  <dt>Session ID</dt>
                  <dd title={m.session_id}>{m.session_id || "—"}</dd>
                  <dt>语音队列</dt>
                  <dd className={m.audio_dropped_chunks ? "loss" : ""}>
                    {m.audio_queued} / 8 块 · 累计丢弃 {m.audio_dropped_chunks}{" "}
                    块
                  </dd>
                  <dt>重连次数</dt>
                  <dd>
                    {m.reconnects} 次 · {m.last_reconnect_reason || "暂无重连"}
                  </dd>
                </>
              )}
              <dt>本机记忆</dt>
              <dd>
                #{v.memory_id} · 最近 {v.turns} / 10 轮
              </dd>
              <dt>当前目标</dt>
              <dd className="goal">{v.goal || "等待明确任务"}</dd>
              <dt>最近识别</dt>
              <dd className="goal">{v.transcript || "暂无转写"}</dd>
              <dt>当前状态</dt>
              <dd className="goal">{v.status}</dd>
            </dl>
            <button
              type="button"
              className="new-task"
              disabled={!native || busy || v.mode !== "Flow"}
              onClick={() => {
                edit("");
                void run("control", { action: "clear_memory" });
              }}
            >
              新任务 / 清空记忆
            </button>
            <small>
              清空会中止操作并恢复人工确认。
              {v.connected && "工作站可能记录内容。"}请勿输入或口述凭据。
            </small>
          </div>
        )}
        {tab === "sources" && (
          <>
            <h2>{v.local ? "选择操作窗口" : "选择共享画面"}</h2>
            <p className="summary">
              {v.local
                ? "只列出未最小化的窗口。选好后，回到主页开启本机 Flow。"
                : "工作站将持续接收所选画面。共享显示器时，切换窗口也会传输新画面。"}
            </p>
            <div className="source-list">
              {sourceList.map((s) => (
                <button
                  key={s.id}
                  disabled={busy || !native}
                  className="choice"
                  aria-pressed={
                    s.id === v.scope && (!v.local || v.window_bound)
                  }
                  onClick={async () => {
                    if (
                      await run("select_source", {
                        id: s.id,
                        session: v.flow_session,
                        local: v.local,
                      })
                    ) {
                      if (active) close();
                      else {
                        setRemote(false);
                        go("settings");
                      }
                    }
                  }}
                >
                  {s.id.startsWith("w") ? (
                    <PanelsTopLeft size={18} />
                  ) : (
                    <Monitor size={18} />
                  )}
                  <span className="truncate" title={s.label}>
                    {s.label}
                  </span>
                  {s.id === v.scope && (!v.local || v.window_bound) && (
                    <Check className="ml-auto" size={17} />
                  )}
                </button>
              ))}
              {sourceList.length === 0 && (
                <p className="empty">
                  暂时没有可选窗口。打开练习页后刷新列表。
                </p>
              )}
            </div>
            <div className="source-actions">
              <button
                className="link"
                disabled={!native || busy}
                onClick={refreshSources}
              >
                <RefreshCw size={14} />
                刷新列表
              </button>
              {!active && (
                <button
                  className="link"
                  disabled={!native || busy}
                  onClick={openPractice}
                >
                  打开练习页
                  <ExternalLink size={13} />
                </button>
              )}
            </div>
          </>
        )}
        {tab === "history" && (
          <>
            <div className="flex items-center gap-3">
              <h2>最近动态</h2>
              {compact && quit}
            </div>
            <p className="summary">
              {v.local
                ? "本机模式不采集画面，停止 Flow 后清空记录。"
                : `本次共享已取样 ${v.count} 帧，停止后清空记录。`}
            </p>
            {v.transcript && (
              <p className="transcript">最近识别　{v.transcript}</p>
            )}
            <ol>
              {(v.history.length ? v.history : [v.status]).map((s, i) => (
                <li key={i}>{s}</li>
              ))}
            </ol>
          </>
        )}
        {tab === "type" && (
          <>
            <h2>{v.local ? "本机指令" : "文字指令与提问"}</h2>
            <p className="summary">
              按 Enter 发送。请先将选定窗口置于助手面板后方。
            </p>
            <form
              className="box"
              onSubmit={async (e) => {
                e.preventDefault();
                if (
                  !busy &&
                  native &&
                  canType(v, text) &&
                  (await run("type_line", { text, session: v.flow_session }))
                )
                  reset();
              }}
            >
              <input
                ref={typing}
                aria-label="文字输入"
                autoComplete="off"
                value={text}
                disabled={busy}
                onChange={(e) => edit(e.target.value)}
                placeholder={
                  v.local
                    ? v.automation
                      ? "输入指令，如「点击蓝色按钮」"
                      : "请先在控制中开启电脑操作"
                    : v.automation
                      ? "描述任务或询问当前画面"
                      : "询问当前画面 · 只读"
                }
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing && e.key === "Enter")
                    e.preventDefault();
                }}
              />
              <button
                aria-label="发送"
                className="send"
                disabled={!native || busy || !canType(v, text)}
              >
                <ArrowUp size={16} />
              </button>
            </form>
            {v.mode === "Waiting" && (
              <p className="warn">请先在主页选择窗口并开启 Flow。</p>
            )}
            {!compact && v.local && (
              <div className="suggestions">
                <small>点击填入指令，可编辑后再发送</small>
                {examples.map((s) => (
                  <button
                    key={s}
                    onClick={() => {
                      edit(s);
                      typing.current?.focus();
                    }}
                  >
                    {s}
                    <ArrowUp size={14} />
                  </button>
                ))}
              </div>
            )}
            {!compact && v.transcript && (
              <p className="transcript">最近识别　{v.transcript}</p>
            )}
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
        {v.skip_review
          ? "本轮免确认"
          : v.automation
            ? "需明确指令"
            : v.local
              ? "仅转写语音"
              : "只读观察"}{" "}
        <span>·</span> F8 急停
        <span className="ml-auto">{v.local ? "本机" : "工作站"} · α4 Dev</span>
      </footer>
    </main>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
