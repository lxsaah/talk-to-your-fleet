"""Hardware regression for delta, the STM32 station. No AI credentials needed.

Needs a flashed board on the LAN, cargo build, and an aimdb built with
`--features transport-tcp` on PATH:

    TYF_DELTA=192.168.1.45 python3 tests/delta_board.py

With probe-rs on PATH and the board attached, it also resets the board and
checks that the outage, the recovery and the hub's catch-up are observed.

With TYF_DELTA_REFLASH=1 it also flashes the v2 firmware and then v1
again, checking each schema change over MCP and the hub's values.

With TYF_DELTA_SERIAL set to the ST-LINK port (e.g. /dev/cu.usbmodem14503 or
/dev/ttyACM0), it then feeds the hub over the USB serial line instead and
checks that the serial client's keepalive resumes the mirror within seconds
of a board reset, on a line that never closes.
"""
import json
import os
import re
import shutil
import signal
import subprocess
import time

CHIP = "STM32H563ZITx"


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


def result(request):
    reply = receive(request)
    assert not reply.get("isError"), reply
    return json.loads(reply["content"][0]["text"])


def call(name, **args):
    return rpc("tools/call", dict(name=name, arguments=args))


def match_delta():
    """Fresh board samples arrive at the hub with the same ID, in milliwatts."""
    def watch(name, key):
        return call("watch_record", endpoint=endpoints[name], record_name=key,
                    new_only=True, count=3, timeout_seconds=8)

    requests = [watch("delta", "power"), watch("hub", "delta")]
    board, hub = [
        {u["value"]["sample"]: u["value"] for u in result(r)["updates"]}
        for r in requests
    ]
    common = board.keys() & hub.keys()
    assert len(common) >= 2, (board, hub)
    for sample in common:
        # v1 firmware sends watts, which the hub upgrades; v2 passes through.
        milliwatts = board[sample].get("milliwatts") or board[sample]["watts"] * 1000
        assert milliwatts == hub[sample]["milliwatts"], (board[sample], hub[sample])
    return max(common)


def flash(version):
    """Builds and flashes the v1 or v2 firmware, as an operator would."""
    features = ["--features", "v2"] if version == 2 else []
    subprocess.run(["cargo", "build", "-q", *features], cwd="firmware", check=True)
    elf = "firmware/target/thumbv8m.main-none-eabihf/debug/talk-to-your-fleet-delta"
    subprocess.run(["probe-rs", "download", "--chip", CHIP, elf], check=True, capture_output=True)
    subprocess.run(["probe-rs", "reset", "--chip", CHIP], check=True, capture_output=True)


def reflash(previous, current):
    """A reflash is an outage plus a declared schema change, seen over MCP."""
    def monitor():
        return call("watch_instance", endpoints=list(endpoints.values()), timeout_seconds=15)

    result(monitor())
    watch = monitor()
    flash(current)
    events = result(watch)["events"]
    deadline = time.monotonic() + 90
    while not any(e["event"] == "schema_changed" for e in events):
        assert time.monotonic() < deadline, events
        events += result(monitor())["events"]
    assert all(e["endpoint"] == endpoints["delta"] for e in events), events
    assert [e["event"] for e in events] == ["unreachable", "reachable", "schema_changed"], events
    change = events[-1]
    assert (change["previous_version"], change["current_version"]) == (previous, current)
    records = result(call("list_records", endpoint=endpoints["delta"]))
    assert records[0]["schema_version"] == current, records
    assert records[0]["name"] == f"fleet_contracts::PowerReadingV{current}", records
    match_delta()
    print(f"reflash v{previous} -> v{current}: outage, recovery and schema change observed")


def exercise():
    receive(rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                   clientInfo=dict(name="delta-test", version="1"))))
    rpc("notifications/initialized", {}, notify=True)

    info = result(call("get_instance_info", endpoint=endpoints["delta"]))
    assert "delta" in json.dumps(info), info
    records = result(call("list_records", endpoint=endpoints["delta"]))
    assert [(r["record_key"], r["schema_type"], r["schema_version"], r["writable"])
            for r in records] == [("power", "power_reading", 1, False)], records
    assert records[0]["name"] == "fleet_contracts::PowerReadingV1", records
    hub = {r["record_key"]: r for r in result(call("list_records", endpoint=endpoints["hub"]))}
    assert hub["delta"]["schema_version"] == 2, hub
    assert hub["delta"]["name"] == "fleet_contracts::PowerReadingV2", hub
    before = match_delta()

    if not shutil.which("probe-rs"):
        print("probe-rs not found: skipping the board reset")
        return
    def monitor():
        return call("watch_instance", endpoints=list(endpoints.values()), timeout_seconds=15)

    baseline = result(monitor())
    assert all(i["status"] == "reachable" for i in baseline["instances"]), baseline
    watch = monitor()
    subprocess.run(["probe-rs", "reset", "--chip", CHIP], check=True, capture_output=True)
    events = result(watch)["events"]
    while not any(e["event"] == "reachable" for e in events):
        events += result(monitor())["events"]
    assert [e["event"] for e in events] == ["unreachable", "reachable"], events
    assert all(e["endpoint"] == endpoints["delta"] for e in events), events
    # A reset starts a new random generation; the hub follows it.
    after = match_delta()
    assert after >> 32 != before >> 32, (before, after)

    if os.environ.get("TYF_DELTA_REFLASH"):
        reflash(1, 2)
        reflash(2, 1)


def serial_keepalive(device):
    """The hub mirrors delta over serial and resumes soon after a board reset."""
    global fleet
    pipes = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    url = f"serial://{device}"
    with subprocess.Popen(["target/debug/talk-to-your-fleet", "--delta", url], **pipes) as fleet:
        try:
            banner = prompt()
            assert re.search(r"^delta\s+Online\s+via hub over serial", banner, re.M), banner
            hub = re.search(r"^hub=(unix://\S+)", banner, re.M).group(1)

            def generation():
                reply = subprocess.run(["aimdb", "--connect", hub, "record", "get", "delta"],
                                       capture_output=True, text=True)
                return json.loads(reply.stdout)["value"]["sample"] >> 32 if reply.returncode == 0 else None

            before = generation()
            assert before is not None
            subprocess.run(["probe-rs", "reset", "--chip", CHIP], check=True, capture_output=True)
            start = time.monotonic()
            while generation() in (before, None):
                # SERIAL_KEEPALIVE_MS is 2 s: a missed ping window plus a reboot.
                assert time.monotonic() - start < 8, "serial mirror did not resume"
                time.sleep(0.25)
            print(f"serial mirror resumed {time.monotonic() - start:.1f}s after the reset")
        finally:
            if fleet.poll() is None:
                send(fleet, "quit")
                assert fleet.wait(timeout=12) == 0


def deadline(*_):
    raise TimeoutError("delta regression timed out")


if __name__ == "__main__":
    delta = os.environ["TYF_DELTA"]
    signal.signal(signal.SIGALRM, deadline)
    signal.alarm(480)
    sequence, pending = 0, {}
    pipes = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    with subprocess.Popen(["target/debug/talk-to-your-fleet", "--delta", delta], **pipes) as fleet:
        try:
            banner = prompt()
            endpoints = dict(re.findall(r"^(\w+)=((?:unix|tcp)://\S+)", banner, re.M))
            assert len(endpoints) == 5, banner
            assert re.search(r"^delta\s+Online\s+power_reading@1", banner, re.M), banner
            with subprocess.Popen(["aimdb", "mcp"], **pipes) as server:
                try:
                    exercise()
                finally:
                    server.terminate()
            send(fleet, "stop delta")
            assert "Reset or reflash it there" in prompt()
        finally:
            if fleet.poll() is None:
                send(fleet, "quit")
                assert fleet.wait(timeout=12) == 0
    if os.environ.get("TYF_DELTA_SERIAL") and shutil.which("probe-rs"):
        serial_keepalive(os.environ["TYF_DELTA_SERIAL"])
    print("Delta regression passed")
