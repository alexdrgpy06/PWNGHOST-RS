"""Discovers and instantiates Plugin subclasses from a directory of .py
files.

Each file is imported by file path (not package import, so plugins don't
need to be installed anywhere) and every Plugin subclass found in it is
instantiated once. A plugin whose import or instantiation fails is skipped
with a logged error rather than crashing the whole sidecar -- one broken
community plugin must not take down every other plugin, which is the whole
point of running this as a separate process from the agent in the first
place.
"""

import importlib.util
import logging
import pathlib

from . import Plugin

log = logging.getLogger("pwnghost_plugind.loader")


def load_plugins(plugin_dir):
    plugin_dir = pathlib.Path(plugin_dir)
    plugins = {}
    if not plugin_dir.is_dir():
        return plugins

    for path in sorted(plugin_dir.glob("*.py")):
        if path.name.startswith("_"):
            continue
        try:
            spec = importlib.util.spec_from_file_location(path.stem, path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
        except Exception:
            log.exception("failed to import plugin file %s", path)
            continue

        for attr_name in dir(module):
            attr = getattr(module, attr_name)
            if isinstance(attr, type) and issubclass(attr, Plugin) and attr is not Plugin:
                try:
                    instance = attr()
                except Exception:
                    log.exception("failed to instantiate plugin class %s in %s", attr_name, path)
                    continue
                name = instance.name or path.stem
                plugins[name] = instance
                log.info("loaded plugin '%s' from %s", name, path)

    return plugins
