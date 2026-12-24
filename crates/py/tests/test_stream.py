import asyncio

import pytest

from chatjimmy import ChatRequest, Client, HttpError, Message
from conftest import Response

LONG = "hello world, this is a long first chunk"  # longer than the parser's 8-byte holdback


def req() -> ChatRequest:
    return ChatRequest([Message.user("x")])


def client(mock) -> Client:
    return Client(base_url=mock.url, max_retries=0)


def chunked(*chunks, **kw):
    async def h(_):
        return Response(chunks=list(chunks), **kw)

    return h


async def collect(stream) -> str:
    return "".join([c async for c in stream])


async def test_stream_yields_text_then_stats(mock):
    mock.set_chat(chunked(LONG, '<|stats|>{"decode_tokens":7}<|/stats|>'))
    c = client(mock)
    stream = c.chat_stream(req())
    text = await collect(stream)
    assert text == LONG == (await c.chat(req())).text
    assert stream.stats.decode_tokens == 7


async def test_stats_none_mid_stream(mock):
    mock.set_chat(chunked(LONG, '<|stats|>{"decode_tokens":7}<|/stats|>'))
    stream = client(mock).chat_stream(req())
    first = await anext(stream)
    assert first and LONG.startswith(first)
    assert stream.stats is None
    await collect(stream)
    assert stream.stats is not None


async def test_stream_text_arrives_before_rest_of_body(mock):
    release = asyncio.Event()
    mock.set_chat(chunked(LONG, release, "<|stats|>{}<|/stats|>"))
    stream = client(mock).chat_stream(req())
    first = await asyncio.wait_for(anext(stream), 2)  # would hang if the client buffered the body
    assert first
    release.set()
    assert first + await collect(stream) == LONG


async def test_stream_without_stats_block(mock):
    mock.set_chat(chunked(LONG))
    stream = client(mock).chat_stream(req())
    assert await collect(stream) == LONG
    assert stream.stats is None


async def test_stream_connection_error_surfaces_on_first_anext():
    stream = Client(base_url="http://127.0.0.1:1", max_retries=0).chat_stream(req())  # must not raise here
    with pytest.raises(HttpError):
        async for _ in stream:
            pass


async def test_mid_stream_disconnect_raises(mock):
    mock.set_chat(chunked(LONG, abort=True))
    with pytest.raises(HttpError):
        await collect(client(mock).chat_stream(req()))


async def test_early_break_cancels_request_and_client_still_works(mock):
    calls = 0

    async def h(_):
        nonlocal calls
        calls += 1
        if calls == 1:
            return Response(chunks=[LONG, asyncio.Event()])  # stalls forever after the first chunk
        return Response(body="ok<|stats|>{}<|/stats|>")

    mock.set_chat(h)
    c = client(mock)
    async for _ in c.chat_stream(req()):
        break
    for _ in range(40):
        if mock.disconnects:
            break
        await asyncio.sleep(0.05)
    assert mock.disconnects == 1
    assert await asyncio.wait_for(c.ask("again"), 2) == "ok"
