import os

from mock_bettercap_full import ScenarioState
from scenario import load_scenario

SCENARIO = os.path.join(os.path.dirname(__file__), "scenario.json")


def test_ap_visible_only_within_its_window():
    st = ScenarioState(load_scenario(SCENARIO))
    assert st.session_at(-1) == {"aps": []}           # before appear(0)
    v = st.session_at(6)                              # after appear(0)+client_join(5)
    assert v["aps"][0]["bssid"] == "d8:ef:42:a8:a2:24"
    assert v["aps"][0]["clients"] == ["b2:68:e6:30:ab:3b"]
    assert st.session_at(41)["aps"] == []             # after disappear(40)


def test_handshake_pending_after_event_time():
    st = ScenarioState(load_scenario(SCENARIO))
    assert st.pending_handshakes(19) == []
    assert st.pending_handshakes(21) == ["d8:ef:42:a8:a2:24"]
