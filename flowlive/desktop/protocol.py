"""A client-local proposal only authorizes a single, human-reviewed action."""

from __future__ import annotations

import io
import time
import unicodedata
from dataclasses import dataclass, field
from typing import Literal, Protocol

from PIL import Image, ImageChops
from pydantic import Field, model_validator

from flowlive.core.protocol import Point, Strict


class DesktopError(Exception):
    """Safe to display. Never forward HTTP responses, screenshots or credentials."""


class TransientCapture(DesktopError):
    """The same target can be sampled again, but no old input is usable."""


@dataclass(frozen=True)
class Window:
    handle: int
    pid: int
    title: str
    readonly: bool = False


class Suggestion(Point):
    kind: Literal["answer", "click", "double_click", "scroll_up", "scroll_down", "type"]
    reason: str = Field(min_length=1, max_length=240)
    text: str = Field(max_length=120)

    @model_validator(mode="after")
    def check_text(self):
        if bool(self.text) != (self.kind == "type"):
            raise ValueError("只有输入操作可以带文字")
        if any(unicodedata.category(c) in {"Cc", "Cf", "Cs", "Zl", "Zp"} for c in self.text + self.reason):
            raise ValueError("拒绝不可见控制字符")
        return self

    def validate_for(self, goal: str):
        if self.kind == "type" and (not self.text.strip() or self.text not in goal):
            raise DesktopError("只允许输入你在本轮指令中逐字提供的文字。")


class Observation(Strict):
    summary: str = Field(min_length=1, max_length=320)


class Step(Suggestion):
    """An autonomous step must identify its target and explicitly classify risk."""

    kind: Literal[
        "answer", "click", "double_click", "scroll_up", "scroll_down", "type", "wait", "done", "ask"
    ]
    target: str = Field(max_length=80)
    review: bool


@dataclass(frozen=True, eq=False)
class Frame:
    window: Window
    origin: tuple[int, int]
    image: Image.Image = field(repr=False)
    at: float = field(default_factory=time.monotonic)

    def pixel(self, point: Point) -> tuple[int, int]:
        return point.x * self.image.width // 1000, point.y * self.image.height // 1000

    def same_surface(self, other: Frame) -> bool:
        return (self.window, self.origin, self.image.size) == (other.window, other.origin, other.image.size)

    def changed(self, other: Frame) -> bool:
        """Ignore small cursor/caret motion for observation only, never for hit testing."""
        if not self.same_surface(other):
            return True
        a, b = (f.image.resize((192, 108)).convert("L") for f in (self, other))
        return sum(ImageChops.difference(a, b).histogram()[10:]) >= 18

    def check(self, other: Frame, point: Point):
        if not self.same_surface(other):
            raise DesktopError("目标窗口、位置或大小已变化，请重新定位。")
        # Allow sparse blinking elsewhere. Require an unchanged neighbourhood at the point.
        x, y = self.pixel(point)
        delta = ImageChops.difference(self.image, other.image)
        if delta.crop((x - 24, y - 24, x + 25, y + 25)).getbbox() or self.changed(other):
            raise DesktopError("画面已变化，已撤销建议。请重新定位。")

    def png(self) -> bytes:
        image = self.image.copy()
        image.thumbnail((1440, 960), Image.Resampling.LANCZOS)
        out = io.BytesIO()
        image.save(out, "PNG", compress_level=2)
        return out.getvalue()


class Surface(Protocol):
    def windows(self) -> list[Window]: ...
    async def capture(self, window: Window) -> Frame: ...
    def activate(self, window: Window) -> None: ...
    def focused(self, window: Window) -> bool: ...
    async def dispatch(self, frame: Frame, action: Suggestion) -> None: ...
    def stopped(self) -> bool: ...
