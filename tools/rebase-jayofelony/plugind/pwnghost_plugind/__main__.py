"""pwnghost-plugind entrypoint: loads plugins, runs the Unix socket event
listener and the loopback HTTP app concurrently, forever."""

import asyncio
import logging
import os
import threading

from .loader import load_plugins
from .socket_server import serve
from .http_app import create_app

SOCKET_PATH = os.environ.get("PLUGIND_SOCKET", "/run/pwnghost/plugind.sock")
PLUGIN_DIR = os.environ.get("PLUGIND_PLUGIN_DIR", "/etc/pwnghost/plugins")
HTTP_HOST = "127.0.0.1"
HTTP_PORT = int(os.environ.get("PLUGIND_HTTP_PORT", "8765"))


def main():
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")
    plugins = load_plugins(PLUGIN_DIR)
    logging.info("loaded %d plugin(s) from %s", len(plugins), PLUGIN_DIR)

    for name, plugin in plugins.items():
        try:
            plugin.on_loaded()
        except Exception:
            logging.exception("plugin '%s' on_loaded failed", name)

    app = create_app(plugins)
    http_thread = threading.Thread(
        target=lambda: app.run(host=HTTP_HOST, port=HTTP_PORT, use_reloader=False),
        daemon=True,
    )
    http_thread.start()

    for name, plugin in plugins.items():
        try:
            plugin.on_ready()
        except Exception:
            logging.exception("plugin '%s' on_ready failed", name)

    asyncio.run(serve(SOCKET_PATH, plugins))


if __name__ == "__main__":
    main()
