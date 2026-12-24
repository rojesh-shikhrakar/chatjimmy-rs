import pytest

from chatjimmy import Client


@pytest.mark.live
async def test_live_ask():
    assert await Client().ask("Say hi")
