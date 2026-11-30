# M9 hardware acceptance

Use the Three Blue Whales Elite ME V6 with BOOT0 in Flash boot position.
Confirm the V6 routing and jumper 13 before selecting a board workload.
Programming overwrites Flash. Obtain operator authorization for each planned batch.

Run these workloads for each of `hsi-no-heap`, `hsi-tlsf`, `hse-no-heap`
and `hse-tlsf`. Preview or build with `-DryRun` or `-BuildOnly`.
After authorization, replace that flag with `-AuthorizeFlash`.

```powershell
./scripts/validation/m9-hardware.ps1 -Workload acceptance -Profile hse-tlsf -BuildOnly
./scripts/validation/m9-hardware.ps1 -Workload button -Profile hse-tlsf -TimeoutSeconds 300 -DryRun
```

Use `-Port COM5` if VCP detection needs an override. Confirm the actual port
before running. The script records the exact image, build, ELF size, SWD,
Flash Verify and raw UART. A capture marker only confirms that the workload
reached its expected stage. Review the entire capture and record independent
measurements and operator observations below.

## Run identity

| Field | Recorded value |
|---|---|
| Date, operator and board revision | |
| Commit and working tree state | |
| ELF SHA-256, workload and clock/heap profile | |
| Rust, probe-rs, ST-Link identity and COM port | |
| Command, exit code and duration | |
| Expected and actual result | |
| Raw artifacts and limitations | |

## PB8 and acoustic fault isolation

Use the `buzzer` workload and wait for `READY`. KEY0 runs the DC window
only. Each debounced WKUP press
starts a two-second DC-on window, a two-second DC-off window and a two-second
2 kHz PWM window. DS0 lights during the sequence. Use repeated triggers or a
scope with a common board-ground connection to capture a complete sequence.
Use a high-impedance voltage probe and insulated tips. Connect the ground
with power off. Measure voltage with power on and resistance or continuity
with power off. Avoid bridging adjacent pads or applying external voltage.

| Location, relative to board GND unless specified | DC off expectation | DC on expectation | Observed off / on |
|---|---|---|---|
| Buzzer supply pad | Near local 3V3 | Near local 3V3 without collapse | |
| PB8 side of R106 | Near 0 V | Near GPIO supply | |
| Q3 base side of R106 | Near 0 V | Forward-biased base-emitter junction | |
| Q3 emitter | Near 0 V | Near 0 V | |
| Q3 collector / buzzer return | Typically near supply through the load | Near ground when Q3 conducts | |
| Buzzer supply minus return | Near 0 V | Near measured supply | |
| Audible sound, operator confirmation | Silent | Audible for a working active buzzer | |

Identify the fitted buzzer marking and confirm the part type against its
documentation. With power off, inspect R106 (120 ohms on the V6 schematic),
Q3 and buzzer solder joints and connections. In-circuit resistance may include
parallel paths. If the supply stays up and Q3 pulls the return low but a
confirmed active part remains silent, inspect the buzzer and its solder joints.
If the collector stays high, use the two sides of R106 and Q3 measurements
to narrow the fault to the base drive or low-side stage. Confirm sound after
repair or on a known-good equivalent V6.

## ADC reference and input

Use the `adc` workload. With power off, verify adjacent C1/ADJ jumper 13.
Confirm VREF+ at the ADC side of R01 and identify a verified VREF-/VSSA
ground point from the V6 net labels. Measure reference span and ADJ/PC1
relative to that same ground with a high-impedance DMM. Use accessible
component pads and header points. Do not bridge the MCU leads.

Record at least 32 consecutive `RAW=` outputs at each stationary setting.
Each output averages 16 conversions. Compute statistics for each window
from the raw log. Firmware MIN/MAX fields cover the entire run.
The estimated input relative to VREF- is mean raw × measured reference
span / 4095. Compare with the independent DMM reading.
Use `max(30 mV, 1% of measured reference span)` as the board-level
engineering limit. Record DMM model, range, accuracy and reference drift.
If uncertainty overlaps the limit, repeat with a suitable instrument before
assigning PASS. The semiconductor specification is separately characterized
under the conditions in Table 62. [ST STM32F103ZE datasheet](https://www.st.com/resource/en/datasheet/stm32f103ze.pdf)

| Position | Samples | Raw min / max / mean / span | VREF span mV | DMM PC1 mV | Estimated mV | Absolute error mV | Uncertainty mV | Result |
|---|---:|---|---:|---:|---:|---:|---:|---|
| Low | | | | | | | | |
| 25% | | | | | | | | |
| 50% | | | | | | | | |
| 75% | | | | | | | | |
| High | | | | | | | | |

## Physical buttons and reliability

Wait for `[M9][BUTTON][EXTI] READY`. For each button log at least 20
accepted press/release pairs and one hold of at least five seconds. Include
alternating and simultaneous presses. Match the named log events against
the operator sequence, including release order. Record filtered short
presses, expected overflow from the software EXTI test and unexpected
events separately. Touch each control only when its prescribed test
starts and leave all released at the end.

For the integrated workload record the ADC/IPC outcomes from UART,
software EXTI runs, TIM4 IRQ, PWM starts/stops, PB8 stop, GPIO LED recovery,
resource lifecycle, WFI Idle entries, switches, TLSF stats, task and MSP
watermarks and any fault or unexpected loss. Confirm the four build/runtime
profiles. Repeat SWD connections, planned Flash + Verify cycles, physical
RESET and cold boot. Record 30 minutes of detached, independently powered
operation and its observed heartbeat or UART output. Keep the debugger
disconnected for the detached run and distinguish software reset from
physical RESET. Reuse unchanged historical evidence with its original ELF
hash when it directly covers the row.

| Check | Expected | Actual / artifact | Result |
|---|---|---|---|
| Physical buttons | Valid pairs, no duplicate or cross-key event | | |
| Integrated RTOS | Complete M7 and M8 workloads plus M9 stress without failures | | |
| SWD | 20 successful attachments | | |
| Flash + Verify | 5 successful planned cycles | | |
| Physical RESET | 5 verified starts | | |
| Cold boot | 5 verified starts | | |
| Detached runtime | At least 30 minutes of stable operation | | |
