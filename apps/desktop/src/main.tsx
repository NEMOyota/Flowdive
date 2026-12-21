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
  PanelsTopLeft,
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
  type View,
} from "./state";
import "./style.css";

const panels: [Tab, string, LucideIcon][] = [
  ["settings", "连接", Settings2],
  ["sources", "画面", Monitor],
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
      user: user.current?.value.trim(),
      password,
      remember,
    });
    if (connected) close();
  }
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
        <button className="icon" onClick={close} aria-label="收起">
          <X size={18} />
        </button>
      </header>
      <nav className="grid grid-cols-4 gap-1">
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
                  disabled={busy || !v.configured || !native}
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
                      ? "当前构建未注入服务器地址，请使用已配置版本。"
                      : "界面预览 · 连接仅在 Windows 客户端可用"}
                  </p>
                )}
              </form>
            ) : (
              <>
                <h2>服务连接</h2>
                <p className="summary">
                  当前版本仅观察和分析，不会点击或输入。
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
                      <small>{v.services[i] ? "在线" : "不可用"}</small>
                    </div>
                  ))}
                </div>
                {!v.ready && (
                  <p className="warn">
                    F8、物理接管或截屏排除不可用，无法开始共享。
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
            <div className="pref flex items-center gap-3">
              {v.default_replies ? (
                <Volume2 size={18} />
              ) : (
                <VolumeX size={18} />
              )}
              <div>
                默认语音回答<small>下次启动生效，建议使用耳机</small>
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
            <h2>最近动态</h2>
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
            <h2>结合画面提问</h2>
            <p className="summary">只读分析 · 支持中文输入，按 Enter 发送。</p>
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
                placeholder="当前画面里有什么？"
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
        只读验证版 <span>·</span> F8 急停
        <button
          className="ml-auto"
          onClick={() => void run("control", { action: "quit" })}
        >
          退出 Flowdive
        </button>
      </footer>
    </main>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
