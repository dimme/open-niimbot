import pytest


@pytest.fixture(autouse=True)
def private_config(tmp_path, monkeypatch):
    """Keep tests away from the real settings and templates."""
    monkeypatch.setenv("OPEN_NIIMBOT_CONFIG", str(tmp_path / "config"))
    return tmp_path / "config"
