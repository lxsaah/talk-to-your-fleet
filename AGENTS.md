# Working on this fleet

Before changing AimDB wiring, read the [usage guide](https://github.com/aimdb-dev/aimdb/blob/554b7e7c5f8b4e40702d59b0d7f5534f116a457e/docs/aimdb-usage-guide.md)
and check APIs against the revision pinned in Cargo.toml.

- Share typed keys, schemas, migrations and simulation in `contracts/`.
  Keep device setup and transport settings in the application.
- Configure one producer per record. Use `.simulate()` for simulated
  meters, `.source()` for drivers, and `.tap()` for side effects.
  Prefer standard connectors and explain any custom protocol or scheduler.
- Run `cargo test --locked` with and without `--no-default-features`.
  After a default host build, run `python3 tests/mcp.py` with the pinned
  CLI. Compare fresh sample IDs and units across peers.
- For firmware changes, build both schemas from `firmware/` as described
  in [the guide](GUIDE.md#add-a-real-board-delta-on-an-stm32). Report hardware checks separately from cross-compilation.
