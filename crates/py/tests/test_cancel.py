import asyncio
import subprocess
import sys
from pathlib import Path

import pytest

from chatjimmy import ChatRequest, Client, Message
from conftest import Response

ROOT = Path(__file__).resolve().parent.parent


def req(text="x") -> ChatRequest:
    return ChatRequest([Message.user(text)])


async def stall(_):
    return Response(delay=30.0)


async def wait_for_disconnects(mock, n: int) -> None:
    for _ in range(40):
        if mock.disconnects >= n:
            return
        await asyncio.sleep(0.05)


async def test_wait_for_timeout_cancels_request(mock):
    mock.set_chat(stall)
    c = Client(base_url=mock.url, max_retries=0)
    with pytest.raises(TimeoutError):
        await asyncio.wait_for(c.chat(req()), 0.1)
    await wait_for_disconnects(mock, 1)
    assert mock.disconnects == 1


async def test_task_cancel_during_batch(mock):
    mock.set_chat(stall)
    c = Client(base_url=mock.url, max_retries=0)
    task = asyncio.create_task(c.chat_many([req("a"), req("b")], 2))
    for _ in range(40):
        if mock.inflight == 2:
            break
        await asyncio.sleep(0.05)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    await wait_for_disconnects(mock, 2)
    assert mock.disconnects == 2


def test_typing_example_passes_mypy_strict():
    r = subprocess.run(
        [sys.executable, "-m", "mypy", "--strict", "tests/typing_example.py"],
        cwd=ROOT, capture_output=True, text=True,
    )
    assert r.returncode == 0, r.stdout + r.stderr
