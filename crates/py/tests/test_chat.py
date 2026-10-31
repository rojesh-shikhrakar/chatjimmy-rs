import asyncio
import socket

import pytest

from chatjimmy import (
    BadStatsError,
    ChatRequest,
    Client,
    EmptyResponseError,
    HttpError,
    Message,
    StatusError,
)
from conftest import STATS_OK, Mock, Response


def client(mock, **kw) -> Client:
    return Client(base_url=mock.url, max_retries=0, **kw)


def req(text="hi", **kw) -> ChatRequest:
    return ChatRequest([Message.user(text)], **kw)


async def test_ask_returns_text(mock):
    assert await client(mock).ask("hello") == "hi"


async def test_chat_returns_text_and_stats(mock):
    r = await client(mock).chat(req())
    assert r.text == "hi"
    assert r.stats.decode_tokens == 2


async def test_chat_sends_request_options(mock):
    await client(mock).chat(req("q", model="m", system_prompt="s", top_k=3))
    body = mock.requests[0]
    assert body["messages"] == [{"role": "user", "content": "q"}]
    assert body["chatOptions"] == {"selectedModel": "m", "systemPrompt": "s", "topK": 3}


async def test_health_and_models(mock):
    mock.set_get("/api/health", '{"status":"ok","backend":"healthy","backendStatus":200,"timestamp":"t"}')
    mock.set_get("/api/models", '{"data":[{"id":"llama3.1-8B","object":"model","created":1,"owned_by":"Taalas Inc."}]}')
    c = client(mock)
    h = await c.health()
    assert h.healthy and h.timestamp == "t" and h.backend_status == 200
    models = await c.models()
    assert [(m.id, m.owned_by) for m in models] == [("llama3.1-8B", "Taalas Inc.")]


async def test_status_error(mock):
    async def h(_):
        return Response(status=400, body="nope")

    mock.set_chat(h)
    with pytest.raises(StatusError) as ei:
        await client(mock).ask("x")
    assert (ei.value.code, ei.value.body) == (400, "nope")


async def test_empty_200_is_empty_response_error(mock):
    async def h(_):
        return Response(body="")

    mock.set_chat(h)
    with pytest.raises(EmptyResponseError):
        await client(mock).ask("x")


async def test_bad_stats_error(mock):
    async def h(_):
        return Response(body="x<|stats|>{nope<|/stats|>")

    mock.set_chat(h)
    with pytest.raises(BadStatsError):
        await client(mock).ask("x")


async def test_connection_refused_is_http_error():
    with pytest.raises(HttpError):
        await Client(base_url="http://127.0.0.1:1", max_retries=0).ask("x")


async def test_lone_surrogate_prompt_raises(mock):
    with pytest.raises(ValueError):  # UnicodeEncodeError is a ValueError
        await client(mock).ask("\ud800")


def test_client_reused_across_event_loops():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    c = Client(base_url=f"http://127.0.0.1:{port}", max_retries=0)

    async def once():
        async with Mock(port=port):
            return await c.ask("x")

    assert asyncio.run(once()) == "hi"
    assert asyncio.run(once()) == "hi"


async def test_calls_can_be_wrapped_in_create_task(mock):
    mock.set_get("/api/health", '{"status":"ok","backend":"healthy"}')
    mock.set_get("/api/models", '{"data":[]}')
    c = client(mock)
    tasks = [
        asyncio.create_task(c.ask("x")),
        asyncio.create_task(c.chat(req())),
        asyncio.create_task(c.chat_many([req()], 1)),
        asyncio.create_task(c.health()),
        asyncio.create_task(c.models()),
    ]
    ask, chat, many, health, models = await asyncio.gather(*tasks)
    assert (ask, chat.text, many[0].text, health.healthy, models) == ("hi", "hi", "hi", True, [])
