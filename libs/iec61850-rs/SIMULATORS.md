# IED & SCADA simulators

These crates ship runnable simulators that model a small substation so you can
exercise the full stack — MMS client/server, reporting, control, and GOOSE
peer-to-peer — without any hardware.

- **IED simulator** (`--bin ied_simulator`, library type `sim::Ied`): a device
  that serves MMS (read/write/browse, reporting, control), publishes its
  breaker/interlock status as GOOSE, and subscribes to a peer IED's GOOSE to
  enforce a cross-IED interlock. Measurements drift over time so a master sees
  live data.
- **SCADA master simulator** (`--bin scada_simulator`, library type
  `sim::Master`): connects to one or more IEDs over MMS, enables their report
  control blocks, prints incoming reports, and issues select-before-operate
  breaker controls. Has an automated `-demo` mode and an interactive command
  shell.
- **In-process demo** (`--bin simulation_demo`): runs two IEDs and a master in
  one process and plays the whole interlock scenario — the easiest way to see
  everything working.

## The model each IED exposes

Logical device `<IEDname>` containing:

| Logical node | Data object | Meaning |
|---|---|---|
| `XCBR1` | `Pos` (DPC, SBO-enhanced) | Circuit-breaker position, controllable |
| `GGIO1` | `IntLo` (SPS) | Interlock status (set from the peer's GOOSE) |
| `MMXU1` | `Hz`, `PhV`, `A` (MV) | Frequency, phase voltage, current |

A buffered Report Control Block `LLN0$BR$brcb01` reports a dataset of the breaker
position, interlock, and the three measurements (data-change + 2 s integrity).

## Quick start — one process

```
cargo run -p iec61850-examples --bin simulation_demo
```

You'll see the master receive reports, close IED1's breaker, then get **blocked**
trying to close IED2 (interlocked over GOOSE), then succeed after reopening IED1.

## Quick start — separate processes

GOOSE travels over UDP multicast (group `239.192.0.1:8102` by default), so
separate processes — even on separate hosts on the same LAN — interconnect
without root.

Terminal 1 and 2 (two IEDs that interlock each other):

```
cargo run -p iec61850-examples --bin ied_simulator -- --name IED1 --mms 127.0.0.1:10201 --appid 0x1001
cargo run -p iec61850-examples --bin ied_simulator -- --name IED2 --mms 127.0.0.1:10202 --appid 0x1002
```

Terminal 3 (SCADA master, automated demo):

```
cargo run -p iec61850-examples --bin scada_simulator -- \
    --ied "IED1=127.0.0.1:10201,IED2=127.0.0.1:10202" --demo
```

Or drive it interactively (omit `--demo`):

```
scada> dash
scada> close IED1
scada> close IED2      # rejected: interlock active
scada> open IED1
scada> close IED2      # now permitted
scada> read IED1 MMXU1$MX$Hz$mag$f
```

Flags: `ied_simulator` takes `--name`, `--mms`, `--goose-group`, `--appid`,
`--closed`; `scada_simulator` takes `--ied` (a `name=addr` list) and `--demo`.
Every binary prints its own `--help`.

## What the interlock demonstrates

1. SCADA sends select-before-operate CLOSE to IED1 → IED1 moves its breaker and
   fires a fast GOOSE burst.
2. IED2 receives IED1's GOOSE, sets its interlock, and reports the change to
   SCADA.
3. SCADA's CLOSE to IED2 is rejected by IED2's own logic with additional cause
   `invalid-position` (the breaker refuses to close while interlocked) — the
   control never reaches the process.
4. SCADA opens IED1; IED2's interlock clears via GOOSE; the CLOSE now succeeds.

This is the IED-to-IED (horizontal) GOOSE communication and the SCADA-to-IED
(vertical) MMS reporting/control working together, exactly as in a real
substation automation system.

## Embedding the simulators

Both simulators are plain library types, so you can script scenarios in Rust:

```rust
let ied = sim::Ied::new(sim::IedConfig::new("IED1", "0.0.0.0:102").with_app_id(0x1001))?;
tokio::spawn({ let i = Arc::clone(&ied); async move { i.run(cancel).await } });

let sink: sim::ReportSink = Arc::new(|ied: &str, r: mms::Report| { /* handle report */ });
let m = sim::Master::new(Some(sim::stdout_logger()), Some(sink));
m.connect("IED1", "127.0.0.1:102").await?;
m.enable_reports().await;
let cause = m.operate("IED1", true).await?;  // close the breaker through SBO
```

The same types drive the integration tests in `crates/sim`, so the scenario
above is exercised on every `cargo test`.
