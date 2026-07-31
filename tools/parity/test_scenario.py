import os

import pytest

from scenario import load_scenario

HERE = os.path.dirname(__file__)
SCENARIO = os.path.join(HERE, "scenario.json")


def test_events_are_time_sorted():
    s = load_scenario(SCENARIO)
    ts = [e["t"] for e in s.events]
    assert ts == sorted(ts)


def test_epoch_assertion_rejects_mismatch():
    s = load_scenario(SCENARIO)
    with pytest.raises(ValueError):
        s.assert_epoch(s.epoch_seconds + 1)


def test_epoch_assertion_accepts_match():
    s = load_scenario(SCENARIO)
    s.assert_epoch(s.epoch_seconds)  # must not raise
