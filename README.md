# Talk to Your Fleet

Run three simulated power stations and a hub as four independent native
AimDB processes on one machine. An operator controls station restarts.
A separate terminal or a local MCP client can inspect the live fleet.

```text
Alpha (420 W)   Beta (315000 mW)   Gamma (280 W)
     └───────────────┼─────────────────┘
             AimX over loopback TCP
                     ↓
           Hub (alpha, beta, gamma)
             all in milliwatts

CLI or MCP client → aimdb → four read-only AimX Unix sockets
```

## Follow a reading through AimDB

Start with [the station](src/station.rs). Its builder configures one typed
`power` record. With the default `sim` feature, `.simulate(profile, rng)` publishes a sample every
second. The `SimProfile` supplies the interval, base power and process generation.
Both reading types implement `Simulatable` and share the same sequence.
They use the previous sample ID to advance, so the readings stay reproducible
regardless of the random seed or wall clock.
A read-only `TcpServer` serves that record to the hub. A separate Unix
socket exposes it to the CLI and MCP clients.

[The hub](src/hub.rs) registers a `TcpClient` for each station. Each
client has its own scheme, so `.link_from("alpha://power")` subscribes
to Alpha's `power` record. AimDB reconnects and restores the subscription
when a station restarts. Both builders finish with `builder.run().await`.

[The shared contracts](src/contracts.rs) declare typed keys, schemas
and one checked `MigrationStep`. Station payloads contain only `sample`
and either `watts` or `milliwatts`. The hub uses these distinct shapes
to select the conversion and report migration counts. It rejects mixed
or unknown fields. A future version with the same fields but different
semantics would need an explicit version signal.

Use the station's declared `SchemaType` metadata to verify the version.
This is what `watch_instance` compares across restarts.

See the [AimDB usage guide](https://github.com/aimdb-dev/aimdb/blob/46e2f05c14545a2bb5c3a939ba8a60653603a05c/docs/aimdb-usage-guide.md)
for the builder and migration patterns.

## Run

Use Linux or macOS with Git, a current stable Rust toolchain, a native
linker and network access for the initial build. Install the matching CLI
from the same revision as the Rust dependencies.

```sh
cargo install --git https://github.com/aimdb-dev/aimdb --rev 46e2f05c14545a2bb5c3a939ba8a60653603a05c aimdb-cli
aimdb run --git https://github.com/lxsaah/talk-to-your-fleet
```

The runner displays the repository and commit before building and executing
code locally. Verify both before accepting. While the repository is private
you need Git read access. Until this change lands on main, use
`aimdb run --path .` from the checked-out branch. The first compilation
can take several minutes. No broker, Docker, model or API key is required.

## Try it with two terminals

Leave the first terminal at `fleet >`. Copy the four endpoint assignments
printed at startup into a second shell. They identify this particular run,
even when other AimDB instances are present.

```sh
aimdb instance list
aimdb --connect "$alpha" record list
aimdb --connect "$alpha" record get power
aimdb --connect "$hub" record get alpha
aimdb --connect "$hub" record list --format json
aimdb --connect "$alpha" watch record power --new --count 5 --timeout 15
aimdb watch instance "$alpha" "$beta" "$gamma" "$hub" --timeout 60
```

In the hub JSON, look at each record's `inbound_routes` statistics.
Alpha and Gamma initially count upgrades from version 1. Beta starts
at version 2 and needs no conversion.

Once the instance watch has a baseline, type `upgrade alpha` in the
first terminal. Alpha goes offline for five seconds and returns at the same
endpoint with `power_reading` version 2. Look for an outage, recovery and
schema change. Beta and Gamma keep publishing.

| Operator command | Effect |
| --- | --- |
| `status` | Show process state and selected schemas |
| `stop beta` | Stop Beta and retain its last value at the hub |
| `start beta` | Resume with the selected schema |
| `downgrade alpha` | Return to v1 watts |
| `upgrade gamma` | Select v2 milliwatts |
| `quit` | Shut down all four processes |

All station commands accept alpha, beta or gamma. Changing a stopped
station's version leaves it stopped until start. Repeating the current
selection has no effect. Ctrl+C, SIGTERM and terminal EOF also shut down
the fleet. Unexpected child exits end the run.

## Add a real board: delta on an STM32

Delta is a fourth station that runs on an STM32H563ZI Nucleo instead of
the host. It produces `power_reading@1` once per second, about 350 W, and
serves it read-only over AimX on two transports: TCP port 7001 over
Ethernet and the ST-LINK USB serial port at 115200 baud. All stations, the
board included, use the same `fleet-contracts` crate in `contracts/`, so
they declare and serialize the same contract types. The hub upgrades
delta's readings with the same `MigrationStep` as Alpha's and Gamma's.

```text
STM32 (delta) ──AimX over TCP or USB serial──▶ Hub (delta, milliwatts)
       ▲
       └── aimdb CLI / aimdb mcp at tcp://BOARD-IP:7001
```

You need the Nucleo connected over USB and, for TCP, an Ethernet cable on a
LAN with DHCP. Install [probe-rs](https://probe.rs), then flash the
firmware:

```sh
cd firmware
cargo run          # flashes over the ST-LINK and prints delta=tcp://BOARD-IP:7001
```

Start the fleet with the board's address. The hub dials the board, so the
firmware needs no host address:

```sh
aimdb run --path . -- --delta BOARD-IP          # or TYF_DELTA=BOARD-IP
aimdb run --path . -- --delta serial:///dev/cu.usbmodemXXXX   # USB serial, no Ethernet
```

The board's TCP endpoint is not found by `aimdb instance list`, which only
scans local Unix sockets. Pass it explicitly, and use a CLI built with TCP
support (`aimdb mcp` is the same binary):

```sh
cargo install --git https://github.com/aimdb-dev/aimdb --rev 46e2f05c14545a2bb5c3a939ba8a60653603a05c aimdb-cli --features transport-tcp
aimdb --connect "$delta" record list         # power, power_reading v1
aimdb --connect "$hub" record get delta      # same sample ID, in milliwatts
aimdb watch instance "$alpha" "$beta" "$gamma" "$hub" "$delta" --timeout 60
```

A serial line has one client. With `--delta serial://…` the hub holds the
line, so inspect the board over TCP, or stop the fleet and use
`aimdb --connect "serial:///dev/cu.usbmodemXXXX?baud=115200"` directly.

### Upgrade delta by reflashing

The firmware comes in two versions built from the same source. The default
build declares `power_reading@1` (watts); `--features v2` declares
`power_reading@2` (milliwatts), converted with the same `Upgrade` step the
hub uses. AimDB does not flash boards: upgrade delta yourself while the
fleet and an instance watch keep running:

```sh
cd firmware
cargo run --features v2    # upgrade: power_reading@2
cargo run                  # roll back: power_reading@1
```

The watch reports delta unreachable, reachable, and `schema_changed v1 → v2`,
just like `upgrade alpha`. The hub passes v2 readings through unchanged and
upgrades v1 readings again after a rollback. `instance info` on delta shows
which firmware is running under `power_reading` in its build information.

Delta has no operator commands: it is not a child process. Press the
board's reset button or run `probe-rs reset --chip STM32H563ZITx` to cause
an outage. Over serial the hub resumes about 2 s after the board boots,
because the serial client's keepalive learns that the board lost its
session. Over TCP it resumes about 10 s after the board has a DHCP lease:
the hub only notices the dead connection when the board answers a
retransmitted ping with a reset.

## Ask an agent

Configure a local stdio client that supports MCP. For clients using
`mcpServers`, use the default read-only mode.

```json
{
  "mcpServers": {
    "aimdb": { "command": "aimdb", "args": ["mcp"] }
  }
}
```

1. “Discover my local fleet. Use instance information and declared record
   schemas to explain which stations still use v1.” Supply the printed
   endpoints if there are multiple runs.
2. “Watch fresh Alpha power readings and the hub's alpha record concurrently.
   Compare matching sample IDs. Does the hub multiply watts by 1000?”
3. “Establish a watch_instance baseline on all four endpoints. Keep calling
   it with the same targets in this session and report outages, recoveries
   and schema changes.” Wait for the baseline and active watch before
   entering `upgrade alpha` yourself.
4. “Use watch_record with new_only and count 3 on both ends. Verify that
   fresh v2 samples arrive unchanged. If no IDs overlap, report uncertainty.”
5. Try stopping and restarting Beta, rolling Alpha back, or upgrading both
   Alpha and Gamma. Ask which records are advancing and which stations
   still declare v1.

The agent observes metadata and delivery. A version change alone cannot
establish that firmware was installed. An instance watch polls during calls
and needs two consecutive failed observations to report an outage. A gap
between calls can hide a short restart. Use the continuous CLI watch to
repeat the experiment. A reachable endpoint alone cannot prove freshness.

## Data path and troubleshooting

Each simulated station starts at its base reading and advances once per second with
a repeating offset of 0, +2, +1, −1, −2, 0 watts. Sample IDs combine a
fleet-wide process generation with a 32-bit tick. Compare identical IDs
because sequential reads can straddle a tick.

Each station binds a loopback port chosen by the OS and waits for the hub
before publishing. Restarts reuse the port. If another process claims a
stopped station's port, restart the fleet to allocate fresh ports. Use a
trusted local machine because these read-only connections are unauthenticated.
The hub retains its last accepted sample while a station is offline or
sends invalid, duplicate or older readings.

If discovery fails, run the client on the same host and user account,
check access to /tmp and recopy endpoints after a full restart. If watch
commands are missing, check which aimdb binary is on PATH. If a Git launch
fails, verify Git credentials or run from a checkout.

## Switch to an external meter

Cargo selects one source at compile time. The default `sim` feature enables
AimDB's `simulatable` feature and the optional `rand` dependency. Building
without default features replaces `.simulate()` with `.source()` and omits
both simulation dependencies. The hub, contracts and operator commands stay
the same.

The [file input](src/sensor.rs) works with a meter driver that exports one
current whole-watt reading per station. To try it from a checkout with test
values, run these commands in the same shell.

```sh
export TYF_SENSOR_DIR="$(mktemp -d)"
echo 420 > "$TYF_SENSOR_DIR/alpha.watts"
echo 315 > "$TYF_SENSOR_DIR/beta.watts"
echo 280 > "$TYF_SENSOR_DIR/gamma.watts"
cargo run --no-default-features
```

For live data, point `TYF_SENSOR_DIR` at the driver's directory. Each file
must exist at startup. Use nonnegative whole watts up to 4,294,967 so the
value also fits in milliwatts. Each station polls once per second and
converts to its selected schema. An unreadable or malformed file skips a
poll. An unchanged valid file still produces a new sample ID, so IDs
measure successful polls and cannot prove that the driver updated the file.

## Tests

```sh
cargo test --locked
cargo test --locked --no-default-features
cargo build --locked
python3 tests/mcp.py
TYF_DELTA=BOARD-IP TYF_DELTA_REFLASH=1 TYF_DELTA_SERIAL=/dev/cu.usbmodemXXXX python3 tests/delta_board.py
```

`tests/delta.rs` checks the hub's delta mirror against a host stand-in for
the board. `tests/delta_board.py` needs the flashed board and a TCP-enabled
`aimdb`. It checks delta over MCP, a reset seen by `watch_instance`, sample
correlation at the hub, a v1 → v2 → v1 reflash, and the serial keepalive
recovery.

The Python 3.9+ regression starts the binary and the pinned CLI's MCP server,
checks discovery, monitors an operator upgrade, matches live samples,
exercises an outage and rollback, and checks endpoint cleanup.

Licensed under Apache-2.0.
