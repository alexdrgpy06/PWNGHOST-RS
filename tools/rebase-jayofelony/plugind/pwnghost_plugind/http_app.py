"""Flask app exposing /plugins/<name>/<path:subpath> -> plugin.on_webhook().

Bound to 127.0.0.1 only (see __main__.py) -- reached exclusively via the
Rust web server's reverse proxy (crates/ui/web/src/proxy.rs), never
directly from the network. It does not need its own auth layer; the Rust
side's existing (currently default-off) Basic Auth is the single point of
control, same as every other route.
"""

from flask import Flask, request


def create_app(plugins):
    app = Flask(__name__)

    @app.route("/plugins/<name>/<path:subpath>", methods=["GET", "POST", "PUT", "DELETE"])
    def plugin_webhook(name, subpath):
        plugin = plugins.get(name)
        if plugin is None:
            return f"plugin '{name}' not found", 404
        try:
            status, body = plugin.on_webhook(
                "/" + subpath, request.method, request.get_data(as_text=True)
            )
        except Exception as e:
            return f"plugin '{name}' on_webhook error: {e}", 500
        return body, status

    return app
