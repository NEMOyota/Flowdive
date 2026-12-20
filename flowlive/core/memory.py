"""Compact, text-only working memory. No frame bytes or untrusted action scripts."""

from __future__ import annotations

import re
from collections import deque
from dataclasses import dataclass, field
from typing import Literal

from pydantic import Field

from .protocol import Strict

FIELDS = {"name": "姓名", "city": "城市"}
NEGATIVE = re.compile(
    r"(别|不|禁止|暂缓|取消|停止|无需|不用|避免|勿|拒绝|不要再)(?:急着|要|用|再|去|先|点|点击|自动|帮我|帮忙|给我|进行|直接|马上|随便|着急|立即|现在|自行|擅自|按|提交按钮)*提交"
)
STOP = re.compile(
    r"^(?:请|先|马上|赶紧|立即|给我)?(?:停|停止|停下|停一下|别动|暂停|取消|停止操作|停止执行|停止任务|打住|算了|stop)(?:吧|来|啊|了)?$",
    re.I,
)
CONFIRM = re.compile(r"^(?:我)?确认提交(?:表单)?$")
SUBMIT = re.compile(r"^(?:请|现在|可以|帮我|直接|麻烦|请帮我|那就|把表单)*(?:提交|提交表单)(?:吧|了)?$")
QUERY = re.compile(
    r"(?:现在|目前).*(?:内容|什么|啥|哪些)|填了(啥|什么|哪些)|表单.*(内容|状态|情况)|填的是什么"
)
NEGATED_EDIT = re.compile(
    r"(?:别|不要|禁止|不用|不许|取消|勿)(?:再|给我|去|把|改|填写|填|修改|动)*(?:姓名|名字|城市)|(?:姓名|名字|城市)(?:先|暂时)?(?:别|不要|不用|勿)(?:改|填|写|动)"
)


def compact(text):
    return re.sub(r"[\s，。！？、,.!?；;：:“”\u200b]", "", text).lower()


class Intent(Strict):
    mode: Literal["edit", "read", "chat", "stop"]
    name: str = Field(max_length=40)
    city: str = Field(max_length=40)


def literal_fields(text):
    """Small offline grammar. Never synthesize a value absent from the utterance."""
    values = {}
    for key, label in (("name", "(?:姓名|名字)"), ("city", "(?:城市|所在市)")):
        match = re.search(
            label + r"[\s，,:：]*(?:这栏|那栏|一栏)?(?:请|帮我|再|要|就|给我)*"
            r"(?:填写为|修改为|修改成|改成|改为|换成|换为|填成|填为|填写|设为|写成|写|填|改|用|是|为)"
            r"[\s，,:：“]*(.{1,40}?)(?=[”\s，。；、,;.!！?？]|(?:然后|再把|并且|先别|不要|城市|姓名|名字|先不|提交)|$)",
            text,
        )
        if match:
            value = match[1].strip("“” \"'。")
            if value and value not in ("什么", "啥", "多少", "哪", "哪里"):
                values[key] = value
    return values


def route(text: str, model: Intent | None = None) -> tuple[str, dict[str, str]]:
    normalized = compact(text)
    if STOP.fullmatch(normalized):
        return "stop", {}
    if SUBMIT.fullmatch(normalized):
        return "submit", {}
    if NEGATED_EDIT.search(normalized):
        return "stop", {}
    if QUERY.search(normalized):
        return "read", {}
    values = literal_fields(text)
    if not values and NEGATIVE.search(normalized):
        return "hold", {}
    if model:
        if model.mode == "stop" and not values:
            return "stop", {}
        for key in FIELDS:
            value = getattr(model, key).strip()
            if model.mode == "edit" and value and value in text and not re.search(r"[，,。！？\n]", value):
                values.setdefault(key, value)
    if values:
        return "edit", values
    if model and model.mode == "read":
        return "read", {}
    return "chat", {}


@dataclass
class Memory:
    goal: str = ""
    constraints: set[str] = field(default_factory=lambda: {"提交必须逐次确认"})
    desired: dict[str, str] = field(default_factory=dict)
    facts: dict[str, str] = field(default_factory=dict)
    actions: deque = field(default_factory=lambda: deque(maxlen=16))
    dialogue: deque = field(default_factory=lambda: deque(maxlen=24))
    submitted: bool = False
    observed_version: int | None = None

    def note(self, who, text):
        self.dialogue.append((who, text[:480]))

    def history(self, budget=720):
        # Conservative UTF-8 byte bound for Qwen byte-level BPE, including separators.
        lines = []
        for who, text in reversed(self.dialogue):
            line = f"{who}: {text}"
            cost = len(line.encode()) + 1
            if cost > budget:
                break
            budget -= cost
            lines.append(line)
        return "\n".join(reversed(lines))

    def revise(self, text, values):
        if NEGATIVE.search(compact(text)):
            self.constraints.add("先别提交")
        self.desired.update(values)
        self.goal = "，".join(
            f"{label} → {self.desired[key]}" for key, label in FIELDS.items() if key in self.desired
        )

    def summary(self):
        return (
            "，".join(f"{label}是{self.facts[k]}" for k, label in FIELDS.items() if k in self.facts)
            or "暂无填写回执"
        )

    def snapshot(self):
        return dict(
            goal=self.goal,
            constraints=sorted(self.constraints),
            facts=self.facts.copy(),
            submitted=self.submitted,
            history=self.history(),
            actions=list(self.actions)[-6:],
        )
