from pwnghost_plugind import Plugin
from pwnghost_plugind.http_app import create_app


class EchoPlugin(Plugin):
    name = "echo"

    def on_webhook(self, path, method, body):
        return 200, f"{method} {path} {body}"


def test_webhook_routes_to_the_named_plugin():
    app = create_app({"echo": EchoPlugin()})
    client = app.test_client()
    resp = client.post("/plugins/echo/hello", data="payload")
    assert resp.status_code == 200
    assert resp.get_data(as_text=True) == "POST /hello payload"


def test_unknown_plugin_returns_404():
    app = create_app({})
    client = app.test_client()
    resp = client.get("/plugins/nope/x")
    assert resp.status_code == 404


def test_plugin_exception_returns_500_not_a_crash():
    class BrokenPlugin(Plugin):
        name = "broken"

        def on_webhook(self, path, method, body):
            raise RuntimeError("boom")

    app = create_app({"broken": BrokenPlugin()})
    client = app.test_client()
    resp = client.get("/plugins/broken/x")
    assert resp.status_code == 500
