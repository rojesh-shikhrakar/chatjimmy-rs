import pytest

from chatjimmy import (
    ChatJimmyError,
    ChatRequest,
    Client,
    DecodeError,
    EmptyResponseError,
    BadStatsError,
    HttpError,
    Message,
    StatusError,
)


def test_message_constructors():
    for ctor, role in [(Message.user, "user"), (Message.assistant, "assistant"), (Message.system, "system")]:
        m = ctor("x")
        assert (m.role, m.content) == (role, "x")


def test_request_defaults():
    r = ChatRequest([Message.user("hi")])
    assert (r.model, r.system_prompt, r.top_k, r.attachment) == ("llama3.1-8B", "", 8, None)


def test_frozen():
    with pytest.raises(AttributeError):
        Message.user("x").content = "y"
    with pytest.raises(AttributeError):
        ChatRequest([Message.user("x")]).model = "m"


def test_request_rejects_non_message():
    with pytest.raises(TypeError):
        ChatRequest(["hi"])


def test_exception_hierarchy():
    for exc in (HttpError, StatusError, EmptyResponseError, BadStatsError, DecodeError):
        assert issubclass(exc, ChatJimmyError) and issubclass(exc, Exception)
    assert issubclass(ChatJimmyError, Exception)


def test_client_rejects_bad_numbers():
    for kwargs in ({"read_timeout": -1.0}, {"connect_timeout": float("nan")}, {"timeout": -0.5}, {"max_retries": -1}):
        with pytest.raises(ValueError):
            Client(**kwargs)


def test_client_defaults_construct():
    Client()
    Client(base_url="http://127.0.0.1:1", timeout=5.0, max_retries=0)
