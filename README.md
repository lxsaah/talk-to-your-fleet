<h1 align="center">Talk to Your Fleet</h1>

<p align="center"><strong>Upgrade one power station from watts to milliwatts while the others keep running.</strong></p>

<p align="center">
Three simulated stations and an <a href="https://aimdb.dev/">AimDB</a> hub on your laptop.<br>
Add a real STM32 as the fourth station, and let a read-only agent watch them all.
</p>

<p align="center">
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-1.98-orange?logo=rust" alt="Rust 1.98"></a>
  <a href="#add-a-real-stm32-power-station"><img src="https://img.shields.io/badge/STM32-H563ZI-03234B?logo=stmicroelectronics" alt="STM32H563ZI"></a>
  <a href="#ask-an-agent"><img src="https://img.shields.io/badge/MCP-read--only-14b8a6" alt="Read-only MCP"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-blue" alt="Apache 2.0"></a>
</p>

<p align="center">
  <a href="#run-locally">Run locally</a> ·
  <a href="#upgrade-a-station">Upgrade a station</a> ·
  <a href="#add-a-real-stm32-power-station">Add an STM32</a> ·
  <a href="#ask-an-agent">Ask an agent</a> ·
  <a href="GUIDE.md">Guide</a>
</p>

<p align="center">
  <img src="assets/upgrade.gif" width="900" alt="Alpha restarts and switches from v1 watts to v2 milliwatts while Beta, Gamma and a simulated STM32 station keep reporting.">
</p>

<p align="center">
  <em>The demo simulates Delta over TCP. Start with three stations or <a href="#add-a-real-stm32-power-station">connect an STM32</a> as the fourth.</em><br>
  <a href="https://aimdb.dev/film/AimDB-launch.mp4">▶ Watch the 60-second teaser</a> ·
  <a href="assets/fleet.mp4">Local MP4 (11 MB)</a>
</p>

<p align="center">
  <img src="assets/fleet-flow.svg" alt="Alpha, Beta, Gamma and optional STM32 station Delta send readings to a hub that stores milliwatts. A read-only CLI or agent inspects each instance.">
</p>

## Why AimDB?

A meter sends `420`. Does that mean 420 watts or 420 milliwatts? During a
rolling firmware update, both answers can be right for different devices.
Guess wrong and that meter contributes 1,000 times too much or too little.

AimDB lets the firmware and hub share the [versioned data contracts](contracts/).
The hub converts v1 readings to milliwatts and accepts v2 readings as they
arrive. Upgrade Alpha and compare the same sample at the station and the hub.
The units on the wire change while the hub keeps adding up milliwatts.

## Run locally

The simulation needs no board, broker or API key. On Linux (glibc), macOS
or WSL 2, start with Git and a C linker. Choose one installation method.

**Quick install** with curl. Accept the Rust 1.98 prompt if needed.

```sh
curl -fsSL https://aimdb.dev/install | sh
```

<details>
<summary>Manual install with rustup and Cargo</summary>

With [rustup](https://rustup.rs/) installed, build the CLI from the same
AimDB revision as the fleet. See the [prerequisites](GUIDE.md#prerequisites)
for platform setup.

```sh
rustup toolchain install 1.98
cargo +1.98 install --locked --git https://github.com/aimdb-dev/aimdb \
  --rev 46e2f05c14545a2bb5c3a939ba8a60653603a05c aimdb-cli
```

</details>

In the same terminal, start the fleet. Verify the commit before approving the build.

```sh
. "${CARGO_HOME:-$HOME/.cargo}/env"
aimdb run --git https://github.com/lxsaah/talk-to-your-fleet
```

Interactive terminals open a live dashboard. Use **↑/↓** to select a station,
**U/D** to upgrade or downgrade it, **S** to stop or start it, **E** to
toggle endpoints and **Q** to quit. The hub total includes held readings
during outages. Sparklines show recent changes on a separate scale per station.

For the original command prompt, append `-- --plain` to the AimDB command.
Redirected input or output selects the prompt automatically.

## Upgrade a station

Press **E** and copy the endpoint assignments into a second terminal and run

```sh
aimdb --connect "$alpha" record get power
aimdb --connect "$hub" record get alpha
```

Compare matching sample IDs. If Alpha sends **420 W**, the hub reports **420,000 mW**.

Press **E** again, select Alpha and press **U** (or type `upgrade alpha` at
`fleet >` in plain mode). Once Alpha returns, repeat the reads.
Both now report milliwatts. Press **Q** or type `quit` in plain mode to stop the fleet.

## Add a real STM32 power station

**Delta** is a fourth station that runs on a microcontroller. The board runs its own
AimDB instance and uses the [same data contracts](contracts/src/lib.rs) as the
stations on your laptop. Its meter is simulated at about 350 W, and the green LED
flashes with each reading.

Press the **blue USER button (B1)** once to pause publishing. After three seconds
the dashboard marks Delta stale and the hub retains its last reading. Press B1
again to resume. **RESET** reboots Delta with publishing enabled. Changing the
schema requires flashing the firmware.

**You need** an ST Nucleo-H563ZI, a USB cable to its ST-LINK connector,
[probe-rs](https://probe.rs), and an Ethernet connection to a network with DHCP that your
computer can reach. No Ethernet? [Use the USB cable alone](GUIDE.md#without-ethernet).

### 1. Flash the board

```sh
git clone https://github.com/lxsaah/talk-to-your-fleet
cd talk-to-your-fleet/firmware
cargo run
```

Wait for `delta=tcp://BOARD-IP:7001` in the log, then press Ctrl+C. The board keeps running.

### 2. Start the fleet with Delta

If a fleet is already running, stop it first. Replace `BOARD-IP` with the address from the log.

```sh
cd ..
aimdb run --path . -- --delta BOARD-IP
```

Press **E** and copy the new endpoint assignments, including `delta`, into your second terminal.
Then compare the board with the hub:

```sh
aimdb --connect "$delta" record get power   # watts, straight from the board
aimdb --connect "$hub" record get delta     # milliwatts, converted by the hub
```

### 3. Upgrade the firmware

Leave the fleet running. From `firmware/` in another terminal, flash version 2:

```sh
cargo run --features v2
```

Delta goes offline while it is flashed, then returns sending milliwatts. The hub
reconnects on its own and the other stations keep running. To roll back, use `cargo run`.

[Full board guide](GUIDE.md#add-a-real-board-delta-on-an-stm32) · [Firmware source](firmware/src/main.rs)

## Ask an agent

[Connect a read-only MCP agent](GUIDE.md#ask-an-agent) and ask

> Which stations still send watts? Show me how the hub converts one reading.

The agent can inspect every station as well as the hub. It discovers the instances on
your computer. If you added Delta over Ethernet, give the agent its `tcp://` address.
Over USB alone, it sees Delta through the hub.

## Learn more

[How it works](GUIDE.md) · [Connect an external meter](GUIDE.md#switch-to-an-external-meter) · [Troubleshooting](GUIDE.md#data-path-and-troubleshooting) · [Apache 2.0](LICENSE)
