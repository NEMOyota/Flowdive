// Offline rendering test: fresh headless Chromium profile, synthetic IPC and
// synthetic labels only. No connection to a running browser or native client.
import { createRequire } from "node:module";
import { mkdir } from "node:fs/promises";
import { resolve, join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
const { chromium } = createRequire(import.meta.url)("playwright-core");
const root = fileURLToPath(new URL("../", import.meta.url));
const dist = join(root, "apps/desktop/dist");
const [executablePath, shotDir] = process.argv.slice(2);
if (shotDir) await mkdir(shotDir, { recursive: true });
const browser = await chromium.launch({
  executablePath,
  headless: true,
  chromiumSandbox: true,
  args: ["--disable-background-networking", "--no-first-run", "--disable-sync"],
});
try {
  const context = await browser.newContext({
    viewport: { width: 460, height: 575 },
    locale: "zh-CN",
    serviceWorkers: "block",
  });
  const errors = [];
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== "http://flowdive.test") {
      errors.push("unexpected request");
      return route.abort();
    }
    if (url.pathname === "/practice.html")
      return route.fulfill({ path: join(root, "docs/practice.html") });
    if (url.pathname === "/")
      return route.fulfill({ path: join(dist, "index.html") });
    if (!/^\/assets\/[a-zA-Z0-9_-]+\.(js|css)$/.test(url.pathname))
      return route.abort();
    return route.fulfill({ path: join(dist, url.pathname) });
  });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  page.setDefaultTimeout(4500);
  await page.addInitScript(() => {
    const memory = {
      local: true,
      connected: false,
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
      mini_ctx: 8192,
      ctx_configured: false,
      rollover_at: 6200,
      owl_ctx: null,
      planner_ctx: null,
      memory_id: 1,
      turns: 0,
      goal: "",
      mode: "Waiting",
      mic: false,
      duplex: false,
      replies: false,
      transcript: "",
      asr_pending: 0,
      ready: true,
      hotkey: true,
      scope: "primary",
      window_bound: false,
      configured: false,
      services: [false, false, false, false],
      status: "请选择练习窗口",
      history: [],
      count: 0,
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
    window.isTauri = true;
    window.actions = [];
    window.state = memory;
    const startup = new Promise((resolve) => {
      window.finishStartup = resolve;
    });
    window.__TAURI_INTERNALS__ = {
      transformCallback: (f) => f,
      invoke: async (cmd, args = {}) => {
        if (cmd === "snapshot") {
          await startup;
          if (window.deferStatus) throw Error("simulated status error");
          return structuredClone(memory);
        }
        if (cmd === "plugin:event|listen") {
          window.panel = (t) => args.handler({ payload: t });
          return 1;
        }
        if (cmd === "sources")
          return [
            { id: "primary", label: "整个桌面 · 主显示器" },
            { id: "w10-22", label: "Flowdive · 离线练习 - 浏览器" },
            { id: "w11-23", label: "记事本" },
          ];
        window.actions.push([cmd, structuredClone(args)]);
        switch (cmd) {
          case "practice":
          case "dismiss":
            break;
          case "select_source":
            if (
              args.session !== memory.flow_session ||
              args.local !== memory.local
            )
              throw Error("stale selector");
            Object.assign(memory, {
              skip_review: false,
              scope: args.id,
              window_bound: args.id.startsWith("w"),
              flow_session: memory.flow_session + 1,
            });
            break;
          case "start_flow":
            if (
              !memory.window_bound ||
              args.session !== memory.flow_session ||
              !args.local
            )
              throw Error("invalid session");
            Object.assign(memory, {
              mode: "Flow",
              flow_session: memory.flow_session + 1,
              status: "本机 · 等待指令",
            });
            break;
          case "control":
            if (args.action === "end")
              Object.assign(memory, {
                mode: "Waiting",
                skip_review: false,
                mic: false,
                transcript: "",
                flow_session: memory.flow_session + 1,
              });
            break;
          case "audio_mode":
            if (
              args.session !== memory.flow_session ||
              !args.input ||
              typeof args.enabled !== "boolean"
            )
              throw Error("invalid mic request");
            Object.assign(memory, {
              mic: args.enabled,
              transcript: "点击蓝色按钮",
            });
            break;
          case "settings":
            if (args.session !== memory.flow_session)
              throw Error("stale settings");
            Object.assign(memory, {
              automation: args.automation,
              scene: args.scene,
            });
            if (!args.automation) memory.skip_review = false;
            break;
          case "temporary_review_mode":
            memory.skip_review = args.enabled;
            break;
          case "type_line":
            memory.status = "已完成 · 控件复查通过";
            memory.history = [
              memory.status,
              "已派发 · 验证变化",
              "复核控件和落点",
              "等待本机单次确认",
            ];
            break;
          default:
            throw Error("unexpected command " + cmd);
        }
      },
    };
  });
  await page.goto("http://flowdive.test/");
  const btn = (name) => page.getByRole("button", { name, exact: true });
  const click = async (name) => btn(name).click();
  const frame = async (name, check = true) => {
    await page.mouse.move(1, 1);
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(() =>
      Promise.allSettled(
        document
          .getAnimations()
          .filter((a) => a.effect?.getTiming().iterations !== Infinity)
          .map((a) => a.finished),
      ),
    );
    const layout = await page.evaluate(() => ({
      width: innerWidth,
      height: innerHeight,
      content: document.documentElement.scrollHeight,
      overflow: document.documentElement.scrollWidth > innerWidth,
      controls: [...document.querySelectorAll("button")]
        .filter((b) => b.offsetWidth > 0 && b.scrollWidth > b.clientWidth + 1)
        .map((b) => b.textContent.slice(0, 10)),
    }));
    console.log(name, JSON.stringify(layout));
    if (shotDir)
      await page.screenshot({ path: resolve(shotDir, name + ".png") });
    assert(!layout.overflow);
    if (check && layout.content > layout.height + 2)
      errors.push(name + " exceeds height");
  };
  await page.waitForFunction(() => typeof window.panel === "function");
  assert.equal(
    await page.getByText(/F8 注册失败/).count(),
    0,
    "pending snapshot is not a failed registration",
  );
  assert.equal(await btn("选择窗口").count(), 0);
  await page.getByText(/正在检查 F8/).waitFor();
  await frame("startup");
  await page.evaluate(() => window.finishStartup());
  await btn("选择窗口").waitFor();
  await frame("home");
  await page.evaluate(() => {
    window.deferStatus = true;
  });
  await page.getByText(/暂时无法读取本机状态/).waitFor();
  assert.equal(await btn("选择窗口").count(), 0);
  assert.equal(await page.getByText(/F8 注册失败/).count(), 0);
  await frame("status-error");
  await page.evaluate(() => {
    window.deferStatus = false;
  });
  await btn("选择窗口").waitFor();
  await click("连接工作站");
  await frame("login");
  await click("本机操作");
  await click("打开练习页");
  await btn("Flowdive · 离线练习 - 浏览器").waitFor();
  assert.equal(await btn("整个桌面 · 主显示器").count(), 0);
  await frame("sources");
  await click("Flowdive · 离线练习 - 浏览器");
  await btn("开启本机 Flow").waitFor();
  await frame("selected");
  await page.evaluate(() =>
    Object.assign(window.state, { hotkey: false, ready: false }),
  );
  await page.getByText(/F8 注册失败/).waitFor();
  assert.equal(await btn("开启本机 Flow").isDisabled(), true);
  await frame("hotkey-conflict");
  await page.evaluate(() =>
    Object.assign(window.state, { hotkey: true, ready: false }),
  );
  await page.getByText(/接管保护或截屏保护不可用/).waitFor();
  assert.equal(await btn("开启本机 Flow").isDisabled(), true);
  await page.evaluate(() =>
    Object.assign(window.state, { hotkey: true, ready: true }),
  );
  await page.getByText(/接管保护或截屏保护不可用/).waitFor({ state: "hidden" });
  await click("开启本机 Flow");
  await btn("停止 Flow").waitFor();
  await frame("active");
  await click("控制");
  const toggle = (name) => page.getByRole("switch", { name, exact: true });
  await toggle("临时免确认").click();
  assert.equal(await toggle("临时免确认").getAttribute("aria-checked"), "true");
  await toggle("电脑操作").click();
  await page.locator(".first-pref").getByText("仅转写语音").waitFor();
  assert.equal(await toggle("临时免确认").isDisabled(), true);
  assert.equal(
    await toggle("临时免确认").getAttribute("aria-checked"),
    "false",
  );
  await toggle("麦克风").click();
  await page.getByText(/最近识别\s+点击蓝色按钮/).waitFor();
  assert.equal(await toggle("电脑操作").getAttribute("aria-checked"), "false");
  assert.equal(
    await page.evaluate(() =>
      window.actions.some(([cmd]) => cmd === "type_line"),
    ),
    false,
  );
  await frame("recognition");
  await toggle("麦克风").click();
  await toggle("电脑操作").click();
  await toggle("麦克风").click();
  await frame("control");
  await click("文字");
  await click("点击蓝色按钮");
  const field = page.getByLabel("文字输入");
  assert.equal(await field.inputValue(), "点击蓝色按钮");
  await frame("text");
  assert.equal(
    await field.evaluate((el) =>
      el.dispatchEvent(
        new KeyboardEvent("keydown", {
          bubbles: true,
          cancelable: true,
          isComposing: true,
          key: "Enter",
        }),
      ),
    ),
    false,
  );
  await field.evaluate((el) =>
    el.dispatchEvent(
      new KeyboardEvent("keydown", {
        bubbles: true,
        cancelable: true,
        isComposing: true,
        key: "Escape",
      }),
    ),
  );
  assert.equal(await field.inputValue(), "点击蓝色按钮");
  await field.press("Enter");
  await page.waitForFunction(() =>
    window.actions.some(([cmd]) => cmd === "type_line"),
  );
  const typed = await page.evaluate(() =>
    window.actions.filter(([cmd]) => cmd === "type_line"),
  );
  assert.deepEqual(typed, [
    ["type_line", { text: "点击蓝色按钮", session: 2 }],
  ]);
  await click("动态");
  await frame("history");
  await click("记忆");
  await frame("memory");
  await click("主页");
  await click("停止 Flow");
  await btn("开启本机 Flow").waitFor();
  assert.equal(
    await page.evaluate(() => window.state.mic || window.state.skip_review),
    false,
  );
  await page.evaluate(() => {
    window.panel("type");
  });
  await page.setViewportSize({ width: 516, height: 95 });
  await field.waitFor();
  await frame("popup");
  await field.fill("旧指令");
  await page.evaluate(() => {
    window.state.flow_session += 1;
  });
  await page.waitForFunction(
    () => document.querySelector('[aria-label="文字输入"]').value === "",
  );
  await page.evaluate(() => window.panel("history"));
  await page.setViewportSize({ width: 516, height: 294 });
  await page.getByText("最近动态").waitFor();
  await frame("drawer");
  await page.setViewportSize({ width: 460, height: 575 });
  await page.evaluate(() => {
    Object.assign(window.state, {
      mode: "Flow",
      local: false,
      connected: true,
      scope: "primary",
      window_bound: false,
      services: [true, true, true, true],
      planner_ctx: 262144,
      owl_ctx: 32768,
      ctx_configured: true,
      mini_ctx: 24576,
      rollover_at: 18432,
      mic: false,
    });
    window.panel("settings");
  });
  await page.getByText("服务连接").waitFor();
  await frame("workstation");
  await click("控制");
  await frame("remote-control");
  assert.deepEqual(errors, []);
  const practice = await context.newPage();
  practice.setDefaultTimeout(3500);
  practice.on("pageerror", (e) => errors.push(e.message));
  await practice.setViewportSize({ width: 1040, height: 680 });
  await practice.goto("http://flowdive.test/practice.html");
  const blue = practice.getByRole("button", { name: "蓝色按钮" });
  await blue.click();
  assert.equal(
    await practice.locator("#count").getAttribute("aria-label"),
    "Flowdive 练习计数 1",
  );
  await practice.getByLabel("练习姓名").fill("小雨");
  assert.equal(await practice.getByLabel("练习姓名").inputValue(), "小雨");
  if (shotDir)
    await practice.screenshot({ path: resolve(shotDir, "practice.png") });
  await practice.getByRole("button", { name: "模拟发送" }).click();
  assert.match(await practice.locator("#result").textContent(), /没有发出数据/);
  await practice.getByRole("button", { name: "重置" }).click();
  assert.equal(await practice.getByLabel("练习姓名").inputValue(), "");
  assert.equal(
    await practice.locator("#count").getAttribute("aria-label"),
    "Flowdive 练习计数 0",
  );
  await practice.emulateMedia({ colorScheme: "dark" });
  await practice.setViewportSize({ width: 640, height: 540 });
  if (shotDir)
    await practice.screenshot({ path: resolve(shotDir, "practice-dark.png") });
  assert.deepEqual(errors, []);
  console.log("Offline panel and practice fixture passed.");
} finally {
  await browser.close();
}
