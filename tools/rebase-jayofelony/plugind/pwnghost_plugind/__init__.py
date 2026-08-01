"""Base class and hook names for pwnghost-plugind community-style plugins.

Mirrors the hook subset documented in
docs/superpowers/specs/2026-08-01-webui-plugin-hybrid-revamp-design.md's
Architecture section. A plugin overrides only the hooks it cares about;
unimplemented hooks are simply absent (same "optional hook, no-op if
absent" convention the existing Lua plugins already use).
"""

HOOKS = (
    "on_loaded",
    "on_ready",
    "on_internet_available",
    "on_handshake",
    "on_epoch",
    "on_webhook",
    "on_ui_update",
)


class Plugin:
    """Base class every sidecar plugin subclasses.

    `name` defaults to the source filename (set by the loader) if left
    unset on the subclass.
    """

    name = ""

    def on_loaded(self):
        pass

    def on_ready(self):
        pass

    def on_internet_available(self):
        pass

    def on_handshake(self, bssid, ssid, hashcat_path, pcapng_path):
        pass

    def on_epoch(self, epoch, status):
        pass

    def on_webhook(self, path, method, body):
        """Return (status_code: int, response_body: str)."""
        return 200, "OK"

    def on_ui_update(self, status):
        pass
