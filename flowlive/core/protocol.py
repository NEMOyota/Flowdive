"""The core does not import HTTP clients, ASGI, model runtimes or Playwright."""

from __future__ import annotations

import asyncio
import time
from collections.abc import Callable
from dataclasses import dataclass, field, replace
from enum import IntEnum
from typing import Annotated, Any, Literal, Protocol
from uuid import uuid4

from pydantic import BaseModel, ConfigDict, Field, TypeAdapter


class Clock:
    def now(self) -> float:
        return time.monotonic_ns() / 1_000_000

    def later(self, ms, callback, *args):
        return asyncio.get_running_loop().call_later(ms / 1000, callback, *args)

    async def sleep(self, ms: float):
        await asyncio.sleep(ms / 1000)


class Priority(IntEnum):
    USER = 0
    TASK = 1
    OBSERVE = 2


@dataclass(frozen=True, slots=True)
class Context:
    session_id: str
    turn_id: int = 0
    epoch: int = 0
    request_id: str = field(default_factory=lambda: uuid4().hex)

    def child(self):
        return replace(self, request_id=uuid4().hex)


@dataclass(frozen=True, slots=True)
class Frame:
    frame_id: int
    version: int
    captured_ms: float
    image: bytes
    width: int
    height: int
    viewport: tuple[int, int]
    revision: int = 0

    def meta(self):
        w, h = self.viewport
        return dict(
            frame_id=self.frame_id,
            page_version=self.version,
            captured_ms=self.captured_ms,
            width=self.width,
            height=self.height,
            scale_x=w / self.width,
            scale_y=h / self.height,
        )


class Strict(BaseModel):
    model_config = ConfigDict(strict=True, extra="forbid", frozen=True)


class Point(Strict):
    x: int = Field(ge=0, lt=1000)
    y: int = Field(ge=0, lt=1000)


class Click(Point):
    kind: Literal["click"]


class Type(Point):
    kind: Literal["type"]
    field: Literal["name", "city"]
    text: str = Field(min_length=1, max_length=40, pattern=r"^[^\p{Cc}]+$")


class Scroll(Strict):
    kind: Literal["scroll"]
    dy: int = Field(ge=-640, le=640)


class Wait(Strict):
    kind: Literal["wait"]
    ms: int = Field(ge=20, le=1500)


class Ask(Strict):
    kind: Literal["ask"]
    question: str = Field(min_length=1, max_length=120)


class Done(Strict):
    kind: Literal["done"]


Action = Annotated[Click | Type | Scroll | Wait | Ask | Done, Field(discriminator="kind")]
ACTIONS = TypeAdapter(Action)


@dataclass(slots=True)
class Request:
    ctx: Context
    role: str
    payload: dict[str, Any]
    priority: Priority = Priority.TASK
    frame: Frame | None = None
    timeout: float = 40.0  # seconds, includes queue wait


@dataclass(slots=True)
class Result:
    text: str = ""
    usage: dict[str, Any] = field(default_factory=dict)


@dataclass(slots=True)
class Receipt:
    ok: bool
    info: str
    field: str | None = None
    value: str | None = None
    submitted: bool = False


Chunk = Callable[[str, Any], None]
Emit = Callable[..., None]


class Backend(Protocol):
    async def run(self, request: Request, chunk: Chunk) -> Result: ...
    async def cancel(self, request_id: str) -> bool | None: ...


class Surface(Protocol):
    async def observe(self) -> Frame: ...
    async def apply(
        self, action: Action, frame: Frame, confirmed: bool, admit: Callable[[], bool]
    ) -> Receipt: ...
    async def close(self) -> None: ...
