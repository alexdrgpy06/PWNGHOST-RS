import textwrap

from pwnghost_plugind import Plugin
from pwnghost_plugind.loader import load_plugins


def test_loads_a_valid_plugin(tmp_path):
    (tmp_path / "hello.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin

        class HelloPlugin(Plugin):
            name = "hello"
    """))
    plugins = load_plugins(tmp_path)
    assert "hello" in plugins
    assert isinstance(plugins["hello"], Plugin)


def test_skips_files_starting_with_underscore(tmp_path):
    (tmp_path / "_helper.py").write_text(
        "from pwnghost_plugind import Plugin\nclass X(Plugin):\n    pass\n"
    )
    assert load_plugins(tmp_path) == {}


def test_broken_plugin_does_not_crash_the_loader(tmp_path):
    (tmp_path / "broken.py").write_text("raise RuntimeError('boom')\n")
    (tmp_path / "good.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin
        class GoodPlugin(Plugin):
            name = "good"
    """))
    plugins = load_plugins(tmp_path)
    assert list(plugins.keys()) == ["good"]


def test_missing_directory_returns_empty(tmp_path):
    assert load_plugins(tmp_path / "does-not-exist") == {}


def test_plugin_without_explicit_name_uses_filename(tmp_path):
    (tmp_path / "myplugin.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin
        class SomeClass(Plugin):
            pass
    """))
    plugins = load_plugins(tmp_path)
    assert "myplugin" in plugins
