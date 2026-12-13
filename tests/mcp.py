"""Run after cargo build with the pinned aimdb on PATH. No AI credentials needed."""
import json
import os
import re
import signal
import subprocess
import time


def send(process, line):
    process.stdin.write(line + "\n")
    process.stdin.flush()


def prompt():
    output = ""
    while not output.endswith("fleet > "):
        char = fleet.stdout.read(1)
        assert char, output
        output += char
    return output


def rpc(method, params, notify=False):
    global sequence
    sequence += 1
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        msg["id"] = sequence
    send(server, json.dumps(msg))
    return sequence


def receive(request):
    while request not in pending:
        message = json.loads(server.stdout.readline())
        if "id" in message:
            pending[message["id"]] = message
    response = pending.pop(request)
    assert "result" in response, response
    return response["result"]


def call(name, **args):
    return rpc("tools/call", dict(name=name, arguments=args))


def result(request):
    reply = receive(request)
    assert not reply.get("isError"), reply
    return json.loads(reply["content"][0]["text"])


def read(name, key="power"):
    return result(call("get_record", endpoint=endpoints[name], record_name=key))["value"]


def match_alpha(field, scale):
    def watch(name, key):
        return call("watch_record", endpoint=endpoints[name], record_name=key,
                    new_only=True, count=3, timeout_seconds=8)

    requests = [watch("alpha", "power"), watch("hub", "alpha")]
    station, hub = [
        {u["value"]["sample"]: u["value"] for u in result(r)["updates"]}
        for r in requests
    ]
    common = station.keys() & hub.keys()
    assert len(common) >= 2, (station, hub)
    for sample in common:
        assert set(station[sample]) == {"sample", field}
        assert set(hub[sample]) == {"sample", "milliwatts"}
        assert station[sample][field] * scale == hub[sample]["milliwatts"]


def exercise():
    receive(rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                   clientInfo=dict(name="fleet-test", version="1"))))
    rpc("notifications/initialized", {}, notify=True)
    found = result(call("discover_instances"))
    cli = subprocess.check_output(["aimdb", "instance", "list", "--format", "json"], text=True)
    for endpoint in endpoints.values():
        path = endpoint.removeprefix("unix://")
        assert any(item.get("socket_path") == path for item in found), found
        assert path in cli, cli

    for name, endpoint in endpoints.items():
        records = result(call("list_records", endpoint=endpoint))
        keys = {"alpha", "beta", "gamma"} if name == "hub" else {"power"}
        assert {r["record_key"] for r in records} == keys, records
        for record in records:
            assert record["schema_type"] == "power_reading", records
            assert record["schema_version"] == (1 if name in ("alpha", "gamma") else 2)
            assert not record["writable"]
            if name == "hub":
                route, = record["inbound_routes"]
                assert route["link"] == record["record_key"] + "://power", route
                stats = route["stats"]
                assert stats["accepted"] > 0, stats
                upgrades = sum(u["count"] for u in stats["upgraded"] if u["from"] == 1)
                assert (upgrades > 0) == (record["record_key"] != "beta"), stats
            else:
                assert record["producer_count"] == 1, record
                assert record["outbound_connector_count"] == 0, record
    match_alpha("watts", 1000)
    others = ["beta", "gamma"]
    before = {name: read(name)["sample"] for name in others}

    def monitor():
        return call("watch_instance", endpoints=list(endpoints.values()), timeout_seconds=12)

    baseline = result(monitor())
    assert baseline["status"] == "baseline", baseline
    assert all(i["status"] == "reachable" for i in baseline["instances"])
    watch = monitor()
    send(fleet, "upgrade alpha")
    offline = result(watch)["events"]
    assert offline == [dict(event="unreachable", endpoint=endpoints["alpha"])], offline
    for name in others:
        assert read(name)["sample"] > before[name]
    events = result(monitor())["events"]
    assert [e["event"] for e in events] == ["reachable", "schema_changed"], events
    assert all(e["endpoint"] == endpoints["alpha"] for e in events)
    change = events[1]
    assert (change["previous_version"], change["current_version"]) == (1, 2)
    prompt()
    match_alpha("milliwatts", 1)
    send(fleet, "stop beta")
    prompt()
    held = read("hub", "beta")
    time.sleep(1.2)
    assert read("hub", "beta") == held
    send(fleet, "start beta")
    prompt()
    assert read("hub", "beta")["sample"] > held["sample"]
    send(fleet, "downgrade alpha")
    prompt()
    match_alpha("watts", 1000)


def deadline(*_):
    raise TimeoutError("fleet regression timed out")


if __name__ == "__main__":
    signal.signal(signal.SIGALRM, deadline)
    signal.alarm(80)
    sequence, pending = 0, {}
    pipes = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    with subprocess.Popen(["target/debug/talk-to-your-fleet"], **pipes) as fleet:
        try:
            endpoints = dict(re.findall(r"^(\w+)=(unix://\S+)", prompt(), re.M))
            assert len(endpoints) == 4
            with subprocess.Popen(["aimdb", "mcp"], **pipes) as server:
                try:
                    exercise()
                finally:
                    server.terminate()
        finally:
            if fleet.poll() is None:
                send(fleet, "quit")
                assert fleet.wait(timeout=12) == 0
    assert all(not os.path.lexists(e.removeprefix("unix://")) for e in endpoints.values())
    print("Fleet regression passed")
