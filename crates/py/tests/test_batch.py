import asyncio

import pytest

from chatjimmy import ChatJimmyError, ChatRequest, ChatResponse, Client, Message, StatusError
from conftest import STATS_OK, Response


def reqs(*prompts) -> list[ChatRequest]:
    return [ChatRequest([Message.user(p)]) for p in prompts]


def client(mock) -> Client:
    return Client(base_url=mock.url, max_retries=0)


def echo(mock, sleep=0.0):
    """Echoes the prompt; "slow" takes 0.3 s, "bad" gets a 400."""

    async def h(body):
        prompt = body["messages"][0]["content"]
        await asyncio.sleep(sleep)
        if prompt == "slow":
            await asyncio.sleep(0.3)
        if prompt == "bad":
            return Response(status=400, body="bad")
        return Response(body=prompt + STATS_OK)

    mock.set_chat(h)


async def test_chat_many_preserves_input_order(mock):
    echo(mock)
    out = await client(mock).chat_many(reqs("slow", "a", "b"), 3)
    assert [r.text for r in out] == ["slow", "a", "b"]


async def test_chat_many_stream_completion_order(mock):
    echo(mock)
    seen = [(i, r) async for i, r in client(mock).chat_many_stream(reqs("slow", "a", "b"), 3)]
    assert len(seen) == 3 and seen[-1][0] == 0
    assert {i for i, _ in seen} == {0, 1, 2}
    assert all(isinstance(r, ChatResponse) for _, r in seen)


async def test_failed_item_is_exception_value(mock):
    echo(mock)
    out = await client(mock).chat_many(reqs("a", "bad", "c"), 3)
    assert out[0].text == "a" and out[2].text == "c"
    assert isinstance(out[1], StatusError) and isinstance(out[1], ChatJimmyError)
    assert (out[1].code, out[1].body) == (400, "bad")


async def test_concurrency_cap(mock):
    echo(mock, sleep=0.05)
    out = await client(mock).chat_many(reqs(*[f"p{i}" for i in range(20)]), 4)
    assert all(isinstance(r, ChatResponse) for r in out)
    assert 2 <= mock.peak_inflight <= 4, mock.peak_inflight


@pytest.mark.parametrize("c", [0, -3])
async def test_nonpositive_concurrency_completes(mock, c):
    echo(mock)
    out = await asyncio.wait_for(client(mock).chat_many(reqs("a", "b"), c), 5)
    assert [r.text for r in out] == ["a", "b"]


async def test_empty_batch(mock):
    c = client(mock)
    assert await c.chat_many([], 4) == []
    assert [x async for x in c.chat_many_stream([], 4)] == []


async def test_non_request_item_is_type_error(mock):
    c = client(mock)
    with pytest.raises(TypeError, match="1"):
        await c.chat_many([reqs("a")[0], "x"], 2)
    with pytest.raises(TypeError, match="1"):
        c.chat_many_stream([reqs("a")[0], "x"], 2)


async def test_gather_50_concurrent_ask(mock):
    echo(mock)
    c = client(mock)
    out = await asyncio.gather(*[c.ask(f"q{i}") for i in range(50)])
    assert out == [f"q{i}" for i in range(50)]
