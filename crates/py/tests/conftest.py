"""Tiny asyncio HTTP/1.1 mock of chatjimmy.ai. One request per connection (Connection: close)."""
from __future__ import annotations

import asyncio
import json
from dataclasses import dataclass, field
from typing import Awaitable, Callable, Union

import pytest_asyncio

STATS_OK = '<|stats|>{"decode_tokens":2}<|/stats|>'


@dataclass
class Response:
    status: int = 200
    body: str = ""
    # When set, the body is sent chunked: str = a chunk, float = sleep seconds, asyncio.Event = wait.
    chunks: list[Union[str, float, asyncio.Event]] | None = None
    # With chunks: close the connection without the terminating chunk.
    abort: bool = False
    # Delay (seconds) before any response bytes are written.
    delay: float = 0.0


Handler = Callable[[dict], Awaitable[Response]]


async def _default_chat(body: dict) -> Response:
    return Response(body="hi" + STATS_OK)


@dataclass
class Mock:
    port: int = 0
    requests: list[dict] = field(default_factory=list)
    inflight: int = 0
    peak_inflight: int = 0
    disconnects: int = 0
    routes: dict[tuple[str, str], Handler] = field(default_factory=dict)

    def __post_init__(self):
        self.routes[("POST", "/api/chat")] = _default_chat

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def set_chat(self, handler: Handler) -> None:
        self.routes[("POST", "/api/chat")] = handler

    def set_get(self, path: str, body: str, status: int = 200) -> None:
        async def h(_: dict) -> Response:
            return Response(status=status, body=body)

        self.routes[("GET", path)] = h

    async def start(self) -> "Mock":
        self._server = await asyncio.start_server(self._conn, "127.0.0.1", self.port)
        self.port = self._server.sockets[0].getsockname()[1]
        return self

    async def stop(self) -> None:
        self._server.close()
        await self._server.wait_closed()

    async def __aenter__(self) -> "Mock":
        return await self.start()

    async def __aexit__(self, *exc) -> None:
        await self.stop()

    async def _conn(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            head = await reader.readuntil(b"\r\n\r\n")
        except (asyncio.IncompleteReadError, ConnectionError):
            writer.close()
            return
        lines = head.decode().split("\r\n")
        method, path, _ = lines[0].split(" ", 2)
        headers = {k.lower(): v for k, v in (l.split(": ", 1) for l in lines[1:] if ": " in l)}
        raw = await reader.readexactly(int(headers.get("content-length", 0)))
        body = json.loads(raw) if raw else {}
        self.requests.append(body)
        self.inflight += 1
        self.peak_inflight = max(self.peak_inflight, self.inflight)
        handler = self.routes.get((method, path))
        respond = asyncio.ensure_future(self._respond(handler, body, writer))
        watch = asyncio.ensure_future(reader.read(1))  # returns b"" when the client hangs up
        try:
            done, _ = await asyncio.wait({respond, watch}, return_when=asyncio.FIRST_COMPLETED)
            if respond not in done:
                self.disconnects += 1
                respond.cancel()
        finally:
            watch.cancel()
            self.inflight -= 1
            writer.close()

    async def _respond(self, handler: Handler | None, body: dict, writer: asyncio.StreamWriter) -> None:
        try:
            if handler is None:
                writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                await writer.drain()
                return
            r = await handler(body)
            if r.delay:
                await asyncio.sleep(r.delay)
            reason = {200: "OK", 400: "Bad Request", 500: "Internal Server Error"}.get(r.status, "Status")
            if r.chunks is None:
                data = r.body.encode()
                writer.write(
                    f"HTTP/1.1 {r.status} {reason}\r\nContent-Length: {len(data)}\r\nConnection: close\r\n\r\n".encode() + data
                )
                await writer.drain()
                return
            writer.write(f"HTTP/1.1 {r.status} {reason}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".encode())
            await writer.drain()
            for item in r.chunks:
                if isinstance(item, str):
                    data = item.encode()
                    writer.write(f"{len(data):x}\r\n".encode() + data + b"\r\n")
                    await writer.drain()
                elif isinstance(item, asyncio.Event):
                    await item.wait()
                else:
                    await asyncio.sleep(item)
            if not r.abort:
                writer.write(b"0\r\n\r\n")
                await writer.drain()
        except (ConnectionError, asyncio.CancelledError):
            raise


@pytest_asyncio.fixture
async def mock():
    async with Mock() as m:
        yield m
