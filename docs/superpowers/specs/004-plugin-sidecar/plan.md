# Plugin Sidecar Infrastructure — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Stand up `pwnghost-plugind`, a Python sidecar process that can host community-style plugins, with a hook subset, a bounded fire-and-forget event channel from the agent, and an HTTP reverse-proxy route — proven with the plumbing alone, zero real plugins installed.

**Architecture:** A new Python process (`tools/rebase-jayofelony/plugind/`, its own systemd unit, `Restart=always`) listens on a Unix socket for newline-delimited JSON events from the agent, and separately runs a loopback-only Flask HTTP server for `on_webhook`-style plugin routes. The Rust agent gets a background task that owns a persistent (auto-reconnecting) socket connection; the main `select!` loop only ever pushes into a bounded `mpsc` channel and never awaits the socket directly. The Rust web server reverse-proxies `/plugins/:name/*` to the sidecar's loopback HTTP port.

**Tech Stack:** Python 3.9 (already on the base image, confirmed live: `python3 -V` → 3.9.2, pip present), Flask (confirmed present: `python3 -c "import flask"` succeeds on-device), Rust (`tokio::net::UnixStream`, new `reqwest` dependency for the reverse proxy — the one genuinely new Rust dependency in this plan).

## Global Constraints

- **No code path from the main `select!` loop may `.await` a socket round-trip to the sidecar.** This is the single most important constraint in this plan, given this session's own history with exactly this failure class (the plugin_webhook lock, the `ping` timeout). The agent only ever does a non-blocking `try_send` into a bounded `mpsc`; a full queue drops the event after one log line.
- Sidecar unreachable, crashed, or mid-restart must never be visible to the agent as anything other than "event silently dropped, logged once." `Restart=always` brings it back; the agent does not track its lifecycle.
- This plan installs **zero real plugins**. Its only job is proving the plumbing: process starts, socket accepts a connection, an event round-trips, the HTTP proxy forwards a request. A trivial test plugin (not a real community port) is used to prove the hook dispatch works end-to-end.
- All existing Rust tests must continue to pass. New Rust code gets real unit tests where it doesn't require the actual socket/process (the reconnect/backoff logic, the event serialization); the live socket round-trip is a flash-verify item, not a unit test.
- Python code: no external dependencies beyond what's already confirmed present on the base image (Flask, stdlib `asyncio`/`socket`/`json`). If a real plugin later needs something else, that's scoped when that plugin is named — not speculatively pre-installed here.

---

## File Structure

| File | Responsibility |
|---|---|
| `tools/rebase-jayofelony/plugind/pwnghost_plugind/__init__.py` | `Plugin` base class, hook name constants |
| `tools/rebase-jayofelony/plugind/pwnghost_plugind/loader.py` | Discovers and loads plugin modules from `/etc/pwnghost/plugins/` |
| `tools/rebase-jayofelony/plugind/pwnghost_plugind/socket_server.py` | Unix socket listener, newline-JSON event dispatch to loaded plugins |
| `tools/rebase-jayofelony/plugind/pwnghost_plugind/http_app.py` | Flask app serving `/plugins/<name>/*` webhook routes, loopback-only |
| `tools/rebase-jayofelony/plugind/pwnghost_plugind/__main__.py` | Entrypoint: loads plugins, starts both listeners concurrently |
| `tools/rebase-jayofelony/plugind/tests/test_loader.py` | Plugin discovery/loading tests (pure Python, no socket/process needed) |
| `tools/rebase-jayofelony/plugind/tests/test_socket_server.py` | Event dispatch tests against an in-process socket pair |

Placed under `tools/rebase-jayofelony/` (not the repo root) because that is
the only directory Docker bind-mounts into the build container (`docker run
... -v "...\tools\rebase-jayofelony:/work" pwnghost-rebase-jayofelony bash
build.sh`, confirmed from this session's actual build invocation) — anything
outside it is invisible to `build.sh` without an extra mount this plan isn't
adding.
| `crates/pwnghost-rs/src/sidecar.rs` | Rust client: bounded `mpsc`, background task, reconnect-with-backoff, fire-and-forget `send_event()` |
| `crates/pwnghost-rs/src/main.rs` | Wire `sidecar::send_event()` at existing hook call sites (handshake, epoch, internet-available) |
| `crates/ui/web/src/proxy.rs` | Reverse proxy `/plugins/:name/*` → sidecar's loopback HTTP port |
| `crates/ui/web/src/server.rs` | Wire the new proxy route |
| `crates/ui/web/Cargo.toml` | Add `reqwest` (the one new Rust dependency this plan introduces) |
| `tools/rebase-jayofelony/overlay/etc/systemd/system/pwnghost-plugind.service` | New systemd unit, `Restart=always` |
| `tools/rebase-jayofelony/build.sh` | Install `plugind/` to `/opt/pwnghost-plugind/`, enable the unit |

## Task Overview

| Task | Description | Files |
|---|---|---|
| 1 | Python: `Plugin` base class + hook constants | `plugind/pwnghost_plugind/__init__.py` |
| 2 | Python: plugin loader (discover `.py` files, instantiate `Plugin` subclasses) | `plugind/pwnghost_plugind/loader.py`, `plugind/tests/test_loader.py` |
| 3 | Python: Unix socket event listener + dispatch | `plugind/pwnghost_plugind/socket_server.py`, `plugind/tests/test_socket_server.py` |
| 4 | Python: Flask HTTP app for `on_webhook` routes | `plugind/pwnghost_plugind/http_app.py` |
| 5 | Python: entrypoint wiring both listeners | `plugind/pwnghost_plugind/__main__.py` |
| 6 | Rust: sidecar client (bounded mpsc, background task, reconnect) | `crates/pwnghost-rs/src/sidecar.rs` |
| 7 | Rust: wire `send_event()` into the main loop | `crates/pwnghost-rs/src/main.rs` |
| 8 | Rust: reverse proxy for `/plugins/:name/*` | `crates/ui/web/src/proxy.rs`, `server.rs`, `Cargo.toml` |
| 9 | Packaging: systemd unit + build.sh install step | `tools/rebase-jayofelony/overlay/...`, `build.sh` |
| 10 | End-to-end proof: trivial test plugin exercising every hook + the HTTP route | `plugind/tests/` (test plugin), flash-verify |

---
