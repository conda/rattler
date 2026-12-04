import pickle

import pytest

import rattler.exceptions


@pytest.mark.parametrize("name", rattler.exceptions.__all__)
def test_exception_module_is_rattler_exceptions(name: str) -> None:
    """Exceptions report the module they are importable from, so pickling works."""
    exc_type = getattr(rattler.exceptions, name)
    assert exc_type.__module__ == "rattler.exceptions"

    restored = pickle.loads(pickle.dumps(exc_type("boom")))
    assert type(restored) is exc_type
    assert restored.args == ("boom",)
