//! Offline commands deliberately have a small grammar. Names come only from the
//! current human instruction. UIA data can match a name but never create a step.
use crate::{
    automation::{Kind, Result, Step, actionable, literal, visible},
    guard::Surface,
};

pub const HELP: &str =
    "本机支持「点击蓝色按钮」「点击练习姓名框并输入“小雨”」「新建标签页」「向下滚动」";
pub const AMBIGUOUS: &str = "找到多个同名控件，未操作";
pub const MISSING: &str = "没有找到唯一可用的同名控件，请检查窗口或控件名称";
pub const NO_TAB: &str = "没有找到活动浏览器标签，未操作";
pub const CHANGED: &str = "控件、窗口或焦点已变化，操作停止";
pub const PASSWORD: &str = "密码或凭据输入请手动完成";
pub const UNVERIFIED: &str = "已派发一次，效果未核实 · 请手动检查";
pub const NOT_BROWSER: &str = "请选中并置前 Chrome、Edge 或 Firefox 的普通浏览器窗口";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Named(String),
    Button(String),
    Field(String),
    Focused,
    BrowserTab,
    Page,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub target: Target,
    pub step: Step,
}

impl Action {
    fn new(target: Target, kind: Kind, text: &str) -> Self {
        let label = match &target {
            Target::Named(s) | Target::Button(s) | Target::Field(s) => s.clone(),
            Target::Focused => "当前输入框".into(),
            Target::BrowserTab => "浏览器新建标签页".into(),
            Target::Page => "当前页面".into(),
        };
        Self {
            target,
            step: Step {
                kind,
                target: label,
                text: text.into(),
                end: String::new(),
                combo: String::new(),
                review: true,
            },
        }
    }

    // This shortcut can only be derived from a locally parsed browser command.
    // It is intentionally absent from the visual planner's key vocabulary.
    pub fn tab_shortcut(&self) -> Result<Self> {
        if self.target != Target::BrowserTab || self.step.kind != Kind::Click {
            return Err(CHANGED);
        }
        let mut action = self.clone();
        action.step.combo = "ctrl+t".into();
        action.step.kind = Kind::Hotkey;
        Ok(action)
    }
}

fn unquote(s: &str) -> Option<&str> {
    for (open, close) in [('“', '”'), ('「', '」'), ('"', '"'), ('‘', '’')] {
        if let Some(rest) = s.strip_prefix(open) {
            return rest.strip_suffix(close).filter(|v| !v.contains(close));
        }
    }
    (!s.contains(['“', '”', '「', '」', '"', '‘', '’'])).then_some(s)
}

fn exact_name(s: &str, field: bool) -> Result<String> {
    let name = s.trim();
    let name = if field {
        name.strip_suffix("输入框")
            .or_else(|| name.strip_suffix("文本框"))
            .or_else(|| name.strip_suffix("编辑框"))
            .or_else(|| name.strip_suffix('框'))
            .unwrap_or(name)
    } else {
        name
    };
    let name = unquote(name.trim()).ok_or(HELP)?;
    if !visible(name)
        || name.chars().count() > 48
        || name.contains(['，', '；', ',', ';', '。'])
        || [
            "然后",
            "接着",
            "并且",
            "顺便",
            "再点",
            "再按",
            "并点",
            "并按",
            "并打开",
            "并新建",
            "并提交",
            "并发送",
        ]
        .iter()
        .any(|v| name.contains(v))
    {
        return Err(HELP);
    }
    if credential(name) {
        return Err(PASSWORD);
    }
    Ok(name.trim().into())
}

pub fn credential(s: &str) -> bool {
    // Keep token markers delimited even in an optimized string pool. Adjacent
    // prefixes otherwise form a token-shaped literal in the portable EXE.
    const PREFIXES: &str = "sk- ghp_ gho_ ghu_ ghs_ ghr_ github_pat_";
    let s = s.to_lowercase();
    if PREFIXES
        .split_ascii_whitespace()
        .any(|prefix| s.contains(prefix))
    {
        return true;
    }
    [
        "密码",
        "口令",
        "密钥",
        "验证码",
        "凭据",
        "私钥",
        "令牌",
        "password",
        "passphrase",
        "passcode",
        "one-time code",
        "api key",
        "api-key",
        "apikey",
        "api_key",
        "private key",
        "authorization",
        "bearer ",
        "secret",
        "token",
    ]
    .iter()
    .any(|k| s.contains(k))
}

fn payload<'a>(original: &str, rest: &'a str) -> Result<&'a str> {
    let raw = rest.trim_start_matches([' ', '：', ':']);
    let quoted = raw.starts_with(['“', '「', '"', '‘']);
    let content = if quoted {
        raw.trim_end_matches(['。', '！', '!'])
    } else {
        raw
    };
    let text = unquote(content).ok_or(HELP)?;
    if !quoted
        && ["然后", "并点击", "并发送", "再按", "并按", "并提交"]
            .iter()
            .any(|p| text.contains(p))
    {
        return Err("请用中文引号标明要输入的原文");
    }
    if !literal(original, text) {
        return Err("请用中文引号标明要输入的原文");
    }
    if credential(text) {
        return Err(PASSWORD);
    }
    Ok(text)
}

fn command(s: &str) -> &str {
    let mut c = s.trim();
    for prefix in ["请", "麻烦", "帮我", "先", "直接"] {
        if let Some(rest) = c.strip_prefix(prefix) {
            c = rest.trim_start()
        }
    }
    c
}

fn explicit_tab_key(s: &str) -> bool {
    command(s)
        .trim_end_matches(['。', '！', '!'])
        .replace(' ', "")
        .eq_ignore_ascii_case("按下ctrl+t")
}
pub fn new_tab(s: &str) -> bool {
    if !actionable(&s.trim().to_lowercase()) {
        return false;
    }
    let cleaned = command(s).trim_end_matches(['。', '！', '!']);
    if explicit_tab_key(s) {
        return true;
    }
    let compact = cleaned
        .replace([' ', '，', ',', '、', '。'], "")
        .replace(['➕', '＋', '+'], "加号")
        .replace("新建一个", "新建")
        .replace("打开一个", "打开")
        .replace("新开一个", "新开");
    let compact = compact.replace("加号号", "加号");
    let rest = compact
        .strip_prefix("点击")
        .or_else(|| compact.strip_prefix("单击"));
    if let Some(plus) = rest {
        return [
            "浏览器顶部标签栏右侧的加号",
            "浏览器标签栏右侧的加号",
            "浏览器标签栏的加号",
            "浏览器顶部的加号",
            "浏览器的加号",
            "浏览器加号",
            "标签栏的加号",
            "标签栏加号",
            "新建标签页按钮",
            "新建标签页",
            "加号",
        ]
        .iter()
        .any(|name| {
            plus.strip_prefix(name).is_some_and(|suffix| {
                (suffix.is_empty() && *name != "加号")
                    || matches!(
                        suffix,
                        "新建标签页"
                            | "打开新标签页"
                            | "新开标签页"
                            | "新建浏览器标签页"
                            | "新开浏览器"
                    )
            })
        });
    }
    matches!(
        compact.as_str(),
        "新建标签页"
            | "新建新标签页"
            | "打开新标签页"
            | "打开新的标签页"
            | "新开标签页"
            | "新建浏览器标签页"
            | "新建空白标签页"
            | "打开空白标签页"
            | "新建标签"
            | "新开标签"
    )
}

fn field_input(original: &str, name: &str, raw: &str) -> Result<Vec<Action>> {
    let field = Target::Field(exact_name(name, true)?);
    let text = payload(original, raw)?;
    Ok(vec![
        Action::new(field.clone(), Kind::Click, ""),
        Action::new(field, Kind::Type, text),
    ])
}
pub fn parse(original: &str) -> Result<Vec<Action>> {
    let c = command(original);
    if !actionable(&original.trim().to_lowercase()) {
        return Err(HELP);
    }
    if new_tab(original) {
        let tab = Action::new(Target::BrowserTab, Kind::Click, "");
        return Ok(vec![if explicit_tab_key(original) {
            tab.tab_shortcut()?
        } else {
            tab
        }]);
    }
    let simple = c.trim_end_matches(['。', '！', '!']);
    let scroll = match simple {
        "向上滚动" | "向上滚动一格" | "上滚" | "往上滚动" => Some(Kind::ScrollUp),
        "向下滚动" | "向下滚动一格" | "下滚" | "往下滚动" => Some(Kind::ScrollDown),
        _ => None,
    };
    if let Some(kind) = scroll {
        return Ok(vec![Action::new(Target::Page, kind, "")]);
    }
    if let Some(rest) = c.strip_prefix('在') {
        for separator in ["中输入", "里输入", "中填写", "里填入"] {
            if let Some((field, raw)) = rest.split_once(separator) {
                return field_input(original, field, raw);
            }
        }
    }
    for verb in ["输入", "键入", "填写", "填入"] {
        if let Some(rest) = c.strip_prefix(verb) {
            return Ok(vec![Action::new(
                Target::Focused,
                Kind::Type,
                payload(original, rest)?,
            )]);
        }
    }
    for (prefix, kind) in [
        ("点击", Kind::Click),
        ("单击", Kind::Click),
        ("双击", Kind::DoubleClick),
        ("右击", Kind::RightClick),
        ("右键点击", Kind::RightClick),
        ("移动鼠标到", Kind::Move),
        ("移到", Kind::Move),
    ] {
        if let Some(rest) = c.strip_prefix(prefix) {
            for separator in [
                "，并输入",
                "并输入",
                "，然后输入",
                "，输入",
                "然后输入",
                "并填写",
            ] {
                if let Some((field, raw)) = rest.split_once(separator) {
                    if kind != Kind::Click {
                        return Err(HELP);
                    }
                    return field_input(original, field, raw);
                }
            }
            let name = rest.trim_end_matches(['。', '！', '!']);
            if matches!(
                name.trim(),
                "加号" | "+" | "＋" | "➕" | "➕号" | "＋号" | "+号"
            ) || name.contains("新开一个浏览器")
            {
                return Err("请明确是新建标签页还是新窗口。本机可用「新建标签页」");
            }
            if let Some(quoted) = name.trim().strip_suffix("按钮")
                && quoted.starts_with(['“', '「', '"', '‘'])
            {
                let button = Target::Button(exact_name(quoted, false)?);
                return Ok(vec![Action::new(button, kind, "")]);
            }
            let field =
                name.ends_with("输入框") || name.ends_with("文本框") || name.ends_with("编辑框");
            let name = exact_name(name, field)?;
            let target = if field {
                Target::Field(name)
            } else {
                Target::Named(name)
            };
            return Ok(vec![Action::new(target, kind, "")]);
        }
    }
    Err(HELP)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Bounds {
    pub fn contains(self, (x, y): (i32, i32)) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// Round once, then re-check the actual mapped pixel. Never clamp an
    /// off-screen center into a different element on the selected monitor.
    pub fn point(self, s: Surface) -> Result<[u16; 2]> {
        let axis = |start: i32, end: i32, origin: i32, span: u32| -> Result<u16> {
            let size = i64::from(end) - i64::from(start);
            let span = i64::from(span);
            let delta = i64::from(start) + size / 2 - i64::from(origin);
            if size < 4 || !(0..span).contains(&delta) {
                return Err(CHANGED);
            }
            Ok(((delta * 1000 + span / 2) / span).min(999) as u16)
        };
        let p = [
            axis(self.left, self.right, s.left, s.width)?,
            axis(self.top, self.bottom, s.top, s.height)?,
        ];
        let pixel = s.map(p[0], p[1]).ok_or(CHANGED)?;
        self.contains(pixel).then_some(p).ok_or(CHANGED)
    }
}

/// The UIA values are transient. Only a boolean goes into the activity log.
pub fn inserted(before: &str, after: &str, literal: &str) -> bool {
    if literal.is_empty() || after.len() != before.len().saturating_add(literal.len()) {
        return false;
    }
    before
        .char_indices()
        .map(|(i, _)| i)
        .chain([before.len()])
        .any(|i| {
            after
                .strip_prefix(&before[..i])
                .and_then(|s| s.strip_prefix(literal))
                .is_some_and(|s| s == &before[i..])
        })
}

pub fn browser(exe: &str, class: &str) -> bool {
    match exe.to_ascii_lowercase().as_str() {
        "chrome.exe" | "msedge.exe" => class == "Chrome_WidgetWin_1",
        "firefox.exe" => class == "MozillaWindowClass",
        _ => false,
    }
}

pub fn plus_name(name: &str) -> bool {
    let s = name.trim().to_lowercase().replace(' ', "");
    let s = s
        .strip_suffix("(ctrl+t)")
        .or_else(|| s.strip_suffix("（ctrl+t）"))
        .unwrap_or(&s);
    matches!(
        s,
        "新建标签页"
            | "新标签页"
            | "打开新标签页"
            | "新建标签"
            | "打开新的标签页"
            | "newtab"
            | "openanewtab"
            | "opennewtab"
    )
}
