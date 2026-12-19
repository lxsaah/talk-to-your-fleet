# Talk to Your Fleet

Run three simulated power stations and an [AimDB](https://aimdb.dev/) hub on your laptop.
Upgrade one station from watts to milliwatts while the others keep running.

<a href="assets/fleet.mp4"><img src="assets/fleet.jpg" width="560" alt="Watch Talk to Your Fleet — four AimDB instances, one read-only agent"></a>

[▶ Watch the 60-second teaser](https://aimdb.dev/film/AimDB-launch.mp4) · [Local MP4 (11 MB)](assets/fleet.mp4)

## Run locally

Use Linux (glibc), macOS or WSL 2 with curl, Git and a C linker.
Accept the Rust 1.98 install prompt if needed.

```sh
curl -fsSL https://aimdb.dev/install | sh
```

In the same terminal, start the fleet. Verify the commit before approving the build.

```sh
. "${CARGO_HOME:-$HOME/.cargo}/env"
aimdb run --git https://github.com/lxsaah/talk-to-your-fleet
```

## Try it with two terminals

Copy the endpoint assignments from startup into a second terminal and run

```sh
aimdb --connect "$alpha" record get power
aimdb --connect "$hub" record get alpha
```

Compare matching sample IDs. If Alpha sends **420 W**, the hub reports **420,000 mW**.

At `fleet >`, type `upgrade alpha`. After five seconds, repeat the reads.
Both now report milliwatts. Type `quit` to stop the fleet.

## Ask an agent

[Connect a read-only MCP agent](GUIDE.md#ask-an-agent) and ask

> Which stations still send watts? Show me how the hub converts one reading.

[How it works](GUIDE.md) · [Add an STM32](GUIDE.md#add-a-real-board-delta-on-an-stm32) · [Troubleshooting](GUIDE.md#data-path-and-troubleshooting) · [Apache 2.0](LICENSE)
