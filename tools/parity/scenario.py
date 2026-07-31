"""Shared, deterministic event timeline both implementations are driven through.

One purpose: be the single definition of "what happened on the radio," so any
behavioral difference between the two stacks is attributable to the
implementation, not to divergent input.
"""
import json
from dataclasses import dataclass


@dataclass
class Scenario:
    name: str
    epoch_seconds: int
    events: list

    def assert_epoch(self, cfg_epoch_seconds: int) -> None:
        """Guard against timeline desync (design R4): both stacks' configured
        epoch must match the scenario's, or the recorded epochs won't line up."""
        if cfg_epoch_seconds != self.epoch_seconds:
            raise ValueError(
                f"config epoch {cfg_epoch_seconds}s != scenario {self.epoch_seconds}s "
                "-- timelines would desync (design R4)"
            )


def load_scenario(path: str) -> Scenario:
    with open(path) as f:
        d = json.load(f)
    events = sorted(d["events"], key=lambda e: e["t"])
    return Scenario(name=d["name"], epoch_seconds=d["epoch_seconds"], events=events)
