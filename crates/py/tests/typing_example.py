"""Exercises the public API with annotations; checked by `mypy --strict` (see test_cancel.py)."""
import asyncio

from chatjimmy import ChatJimmyError, ChatRequest, ChatResponse, Client, Message, Stats


async def main() -> None:
    client = Client(base_url=None, connect_timeout=5.0, read_timeout=30.0, timeout=None, max_retries=3)
    text: str = await client.ask("hi")
    req = ChatRequest([Message.user("hi"), Message.assistant("yo")], model="m", system_prompt="s", top_k=4)
    resp: ChatResponse = await client.chat(req)
    stats: Stats | None = resp.stats
    if stats is not None:
        tokens: int = stats.decode_tokens
        rate: float = stats.decode_rate

    stream = client.chat_stream(req)
    async for chunk in stream:
        piece: str = chunk
    final: Stats | None = stream.stats

    results = await client.chat_many([req, req], 4)
    for r in results:
        if isinstance(r, ChatJimmyError):
            print(r)
        else:
            print(r.text)
    async for i, item in client.chat_many_stream([req], concurrency=4):
        index: int = i
        if isinstance(item, ChatResponse):
            print(item.text)

    healthy: bool = (await client.health()).healthy
    first_model: str = (await client.models())[0].id
    print(text, tokens, rate, piece, final, index, healthy, first_model)


asyncio.run(main())
