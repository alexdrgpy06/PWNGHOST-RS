"""Capture/session record schema shared by the mock, capture, and diff engine.

Field names and types are the design spec (§7) verbatim, so the simulated and
hardware harnesses emit interchangeable records that the diff engine can align.
"""
from __future__ import annotations

import json
from dataclasses import dataclass, field, asdict
from enum import Enum

IMPLS = {"rust", "pwnagotchi"}
SOURCES = {"sim", "hw"}
ACTIONS = {"recon", "deauth", "associate", "hop", "none"}


class Verdict(str, Enum):
    """Per-field comparison outcome from the diff engine."""

    MATCH = "match"
    BENIGN_DIFF = "benign_diff"
    DIVERGENCE = "divergence"
    # A pwnagotchi subsystem that could not run headless under qemu (design R1).
    # Recorded, never faked.
    UNSUPPORTED_IN_SIM = "unsupported_in_sim"


@dataclass
class Record:
    impl: str          # "rust" | "pwnagotchi"
    source: str        # "sim" | "hw"
    t: int             # scenario seconds (sim) or uptime seconds (hw)
    epoch: int
    action: str = "none"           # recon|deauth|associate|hop|none
    mood: str | None = None
    channel: int | None = None
    aps_seen: int = 0
    clients_seen: int = 0
    action_target: str | None = None
    handshakes_total: int = 0
    mem_mb: float | None = None
    temp_c: float | None = None
    services: dict = field(default_factory=dict)
    errors: list = field(default_factory=list)
    frame_png: str | None = None   # sim only

    def to_json(self) -> str:
        return json.dumps(asdict(self), sort_keys=True)

    @classmethod
    def from_json(cls, line: str) -> "Record":
        return cls(**json.loads(line))


def validate_record(d: dict) -> None:
    """Raise ValueError if a decoded record dict violates the schema."""
    if d.get("impl") not in IMPLS:
        raise ValueError(f"impl must be one of {IMPLS}, got {d.get('impl')!r}")
    if d.get("source") not in SOURCES:
        raise ValueError(f"source must be one of {SOURCES}, got {d.get('source')!r}")
    if d.get("action", "none") not in ACTIONS:
        raise ValueError(f"action must be one of {ACTIONS}, got {d.get('action')!r}")
