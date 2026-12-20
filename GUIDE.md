# Talk to Your Fleet — Reference guide

[Back to the quickstart](README.md)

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

[The shared contracts](contracts/src/lib.rs) declare typed keys, schemas
and one checked `MigrationStep`. Station payloads contain only `sample`
and either `watts` or `milliwatts`. The hub uses these distinct shapes
to select the conversion and report migration counts. It rejects mixed
or unknown fields. A future version with the same fields but different
semantics would need an explicit version signal.

Use the station's declared `SchemaType` metadata to verify the version.
This is what `watch_instance` compares across restarts.

See the [AimDB usage guide](https://github.com/aimdb-dev/aimdb/blob/55fe6d0ad933692e2469e66eeffbd818b1268163/docs/aimdb-usage-guide.md)
for the builder and migration patterns.

## Prerequisites

- **Linux or macOS.** All four instances run on one host.
- **Git**, to fetch this repository and the pinned AimDB crates on the
  first build.
- **The Rust toolchain**, installed with [rustup](https://rustup.rs), plus
  the native linker of your platform (Xcode Command Line Tools on macOS,
  `build-essential` or equivalent on Linux). The pinned AimDB revision
  needs Rust 1.98. Inside this repository `rust-toolchain.toml` selects it
  whatever your default toolchain is, but the CLI install below runs
  outside the repository, so install 1.98 first:

  ```sh
  rustup toolchain install 1.98
  ```

- **The AimDB CLI** from the same revision as the Rust dependencies. It
  provides `aimdb run`, the inspection commands and `aimdb mcp`:

  ```sh
  cargo +1.98 install --locked --git https://github.com/aimdb-dev/aimdb --rev 46e2f05c14545a2bb5c3a939ba8a60653603a05c aimdb-cli
  ```

  `+1.98` builds with the pinned compiler, and `--locked` uses the
  dependency versions AimDB was tested with.

- **Network access** for the first build. No broker, Docker, model or API
  key is required.
- **Python 3.9+**, only to run the regression tests.

The walkthrough below needs no hardware. The optional STM32 station is
described separately under [Add a real board](#add-a-real-board-delta-on-an-stm32).

## Run

```sh
aimdb run --git https://github.com/lxsaah/talk-to-your-fleet
```

The runner displays the repository and commit before building and executing
code locally. Verify both before accepting. To run a local checkout, use
`aimdb run --path .` from the repository root. The first compilation
can take several minutes.

## Try it with two terminals

In the dashboard press **E**. Copy the four endpoint assignments
into a second shell. They identify this particular run,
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

Once the instance watch has a baseline, press **E** again in the first
terminal, select Alpha with **↑/↓** and press **U**. Alpha goes offline
for five seconds and returns at the same
endpoint with `power_reading` version 2. Look for an outage, recovery and
schema change. Beta and Gamma keep publishing.

Use **D** to downgrade, **S** to stop or start and **Q** to quit.
The dashboard dims and locks **D** on v1 and **U** on v2.
The dashboard reads the hub's latest milliwatts. It displays the equivalent
watts for v1 host stations using the supervisor's selected version. Delta
shows the normalized reading only. A feed with no new sample for three
seconds becomes stale. The total includes held values, so it can include
stations that are offline. Use the direct reads above to verify migration.

For a line prompt, run `aimdb run --path . -- --plain` or `cargo run -- --plain`.
Pipes also select this mode. Copy the assignments printed at startup and
enter these commands at `fleet >`.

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

For Claude Code, `aimdb mcp install --claude-code` writes this entry to
`.mcp.json` in the current directory. Start a new session there and approve
the server.

1. “Discover my local fleet. Use instance information and declared record
   schemas to explain which stations still use v1.” Supply the printed
   endpoints if there are multiple runs.
2. “Watch fresh Alpha power readings and the hub's alpha record concurrently.
   Compare matching sample IDs. Does the hub multiply watts by 1000?”
3. “Establish a watch_instance baseline on all four endpoints. Keep calling
   it with the same targets in this session and report outages, recoveries
   and schema changes.” Wait for the baseline and active watch before
   pressing **U** on Alpha or entering `upgrade alpha` yourself.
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

## Add a real board: delta on an STM32

This part is optional. It adds a fifth AimDB instance, a fourth station
called delta, that runs on a microcontroller instead of your computer. Delta
produces readings of about 350 W and declares `power_reading@1`, like Alpha
and Gamma.

[Delta's firmware](firmware/src/main.rs) runs on real hardware with a
simulated meter. It enables `fleet-contracts/sim` and uses the same
`Simulatable` implementation as the host. The standard `.simulate()` publishes
unconditionally, so Delta uses one `.source()` to skip ticks while paused.
A `.tap()` pulses the green LED for 100 ms per reading. The read-only `TcpServer` and `SerialServer` expose that
one record. At the hub, both transports feed the same `.link_from()`
and migration step as the host stations.

The firmware's `v2` feature selects the typed key and schema. To check
both builds without flashing, run `cargo build --locked` and
`cargo build --locked --features v2` from `firmware/`.

```text
STM32 (delta) ──AimX over Ethernet or USB serial──▶ Hub (delta, milliwatts)
       ▲
       └── aimdb CLI / aimdb mcp at tcp://BOARD-IP:7001
```

### What you need

| Item | Why |
| --- | --- |
| An ST Nucleo-H563ZI board | The firmware targets this board and its pinout. Other boards need code changes. |
| A USB cable to the board's ST-LINK connector | Flashing, logs and the optional serial link to the hub. |
| An Ethernet cable to a LAN with DHCP, reachable from your computer | Lets the CLI and your agent inspect the board. Without it, the board can only feed the hub over USB. |
| [probe-rs](https://probe.rs) | Flashes the firmware. AimDB does not flash boards. |
| The ARM target `thumbv8m.main-none-eabihf` | Installed automatically by rustup from `firmware/rust-toolchain.toml` on the first build. |
| An `aimdb` CLI with TCP support | Opens the board's `tcp://` endpoint. The prebuilt CLI from `https://aimdb.dev/install` includes it. |

If you installed the prebuilt CLI as in the [quickstart](README.md#run-locally),
skip this step. A CLI built with the `cargo install` command under
[Prerequisites](#prerequisites) has no TCP support, so reinstall it with the
feature enabled. `aimdb mcp` is the same binary, so your agent gains TCP
access too:

```sh
cargo +1.98 install --locked --force --git https://github.com/aimdb-dev/aimdb --rev 46e2f05c14545a2bb5c3a939ba8a60653603a05c aimdb-cli --features transport-tcp
```

### Flash the board and start the fleet

```sh
cd firmware
cargo run          # flashes over the ST-LINK and prints delta=tcp://BOARD-IP:7001
```

Note the address from the last log line, stop `cargo run` with Ctrl+C (the
board keeps running), and start the fleet from the repository root with
that address. The hub connects to the board, so the board needs no
configuration:

```sh
aimdb run --path . -- --delta BOARD-IP          # or TYF_DELTA=BOARD-IP
```

The dashboard adds a `delta` row. Press **E** to find the
`delta=tcp://…` assignment to copy into your second shell.

### Pause and resume Delta

On either USB serial or Ethernet, press **B1** (blue USER) once. A held press
counts once. The green LED stops flashing and the board keeps serving the
last sample. After three seconds without a new sample the dashboard shows
`stale`. The hub still includes that value in its total.

Run `aimdb --connect "$hub" record get delta` twice, a second apart. The
sample ID should stay the same. Press B1 again. On the next one-second tick
the ID advances, the LED flashes and the dashboard returns to `live`.
**RESET** reboots Delta with publishing enabled and a new boot ID.
The Stations header shows Delta’s last observed boot ID over USB or TCP.
When the ID changes, the dashboard logs `delta reboot detected` with both IDs.
The first reading sets the baseline. Pausing and resuming keeps the same ID.
Neither button changes the schema.

### What changes for you

- `aimdb instance list` and the agent's discovery do not find the board.
  They only scan local Unix sockets. Pass `$delta` explicitly, or give the
  agent the printed address.
- Inspect it like the other stations:

  ```sh
  aimdb --connect "$delta" record list         # power, power_reading v1
  aimdb --connect "$hub" record get delta      # same sample ID, in milliwatts
  aimdb watch instance "$alpha" "$beta" "$gamma" "$hub" "$delta" --timeout 60
  ```

- Delta is not a child process, so the operator commands do not apply to
  it. Press the board's reset button or run
  `probe-rs reset --chip STM32H563ZITx` to cause an outage. The hub keeps
  delta's last value and resumes on its own, about 10 s after the board has
  its DHCP lease again.
- To upgrade delta, reflash it. The firmware comes in two versions built
  from the same source:

  ```sh
  cd firmware
  cargo run --features v2    # upgrade: power_reading@2 (milliwatts)
  cargo run                  # roll back: power_reading@1 (watts)
  ```

  An instance watch reports delta unreachable, reachable, and
  `schema_changed v1 → v2`, just like `upgrade alpha`. `aimdb --connect
  "$delta" instance info` shows the running firmware's `power_reading`
  version in its build information.

### Without Ethernet

The board also serves AimX over the ST-LINK USB serial port, so the hub can
read it without a network:

```sh
aimdb run --path . -- --delta serial:///dev/cu.usbmodemXXXX   # Linux: /dev/ttyACM0
```

`aimdb serial list` shows the port. A serial line has one client, and here
it is the hub, so the CLI and your agent cannot reach the board directly;
the hub's `delta` record is what you inspect. After a board reset the hub
resumes within about 2 s. To inspect the board itself over USB, stop the
fleet and use `aimdb --connect "serial:///dev/cu.usbmodemXXXX?baud=115200"`.

## Data path and troubleshooting

Each simulated station starts at its base reading and advances once per second with
a repeating offset of 0, +2, +1, −1, −2, 0 watts. Sample IDs combine a
generation with a 32-bit tick. The supervisor assigns increasing generations
to host stations. Delta picks a random 20-bit boot ID in a separate range.
The hub accepts a lower boot ID after a reset and rejects duplicate or
older ticks within a boot. If two consecutive boots pick the same ID,
the hub waits until the tick passes the last accepted one. Compare
identical IDs because sequential reads can straddle a tick.

Each host station binds a loopback port chosen by the OS and waits for the hub
before publishing. Restarts reuse the port. If another process claims a
stopped station's port, restart the fleet to allocate fresh ports. Use a
trusted local machine because these read-only connections are unauthenticated.
The hub retains its last accepted sample while a station is offline or
sends invalid, duplicate or older readings.

If discovery fails, run the client on the same host and user account,
check access to /tmp and recopy endpoints after a full restart. If
`--connect tcp://…` reports that the scheme is not built in, install the
prebuilt CLI or rebuild it with `--features transport-tcp`. If the board's endpoint does not
answer, check its Ethernet link and DHCP lease, and the address in the
flash log. If watch
commands are missing, check which aimdb binary is on PATH. If a Git launch
fails, verify Git credentials or run from a checkout.

## Switch to an external meter

For the host stations, Cargo selects one source at compile time. The default `sim` feature enables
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
# with a flashed board (see "Add a real board"):
TYF_DELTA=BOARD-IP TYF_DELTA_REFLASH=1 TYF_DELTA_SERIAL=/dev/cu.usbmodemXXXX python3 tests/delta_board.py
```

`tests/delta.rs` checks the hub's delta mirror against a host stand-in for
the board over TCP and a virtual serial port. The serial case runs on Linux only;
macOS cannot set a baud rate on a virtual port, so it is skipped there. `tests/delta_board.py` needs the flashed board and a TCP-enabled
`aimdb`. It checks delta over MCP, a reset seen by `watch_instance`, sample
correlation at the hub, a v1 → v2 → v1 reflash, and the serial keepalive
recovery.

The Python 3.9+ regression starts the binary and the pinned CLI's MCP server,
checks discovery, monitors an operator upgrade, matches live samples,
exercises an outage and rollback, and checks endpoint cleanup.

Licensed under Apache-2.0.
