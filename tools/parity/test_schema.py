import json

from schema import Record, Verdict, validate_record


def test_record_roundtrips_json():
    r = Record(
        impl="rust", source="sim", t=20, epoch=1, mood="Intense",
        channel=6, aps_seen=5, clients_seen=1, action="deauth",
        action_target="d8:ef:42:a8:a2:24", handshakes_total=1,
        mem_mb=146, temp_c=48.3,
        services={"capture_backend": "up", "web": "up"},
        errors=[], frame_png="frames/0001.png",
    )
    line = r.to_json()
    back = Record.from_json(line)
    assert back == r


def test_validate_rejects_bad_impl():
    bad = '{"impl":"go","source":"sim","t":0,"epoch":0,"action":"none"}'
    try:
        validate_record(json.loads(bad))
        assert False, "expected ValueError"
    except ValueError as e:
        assert "impl" in str(e)


def test_verdict_values():
    assert {v.value for v in Verdict} == {
        "match", "benign_diff", "divergence", "unsupported_in_sim"
    }
