# MPX analyzer

Software for measurements on FM broadcast signals with an RTL-SDR Blog V3 receiver.
The main goals are accuracy first, then speed. The targets are Fedora 44/45 and Windows 10/11.

**Status: phase 2 of 6.** All measurements operate with files of receiver samples. The program
cannot control a receiver yet, and it has no display yet.

| Phase | Contents | Status |
|---|---|---|
| 1 | Signal processing library, simulator, calibrator, CI | Done |
| 2 | Deviation statistics, pilot, MPX power, stereo, RDS, RDS2, SCA, reflections | Done |
| 3 | RTL-SDR driver, file and sound card input, dBµV calibration | - |
| 4 | Display in a Chrome app window | - |
| 5 | Band scan, logger, alarms, reports, recording, server mode | - |
| 6 | Fedora and Windows packages, user guide | - |

## Build

You need Rust 1.94 or newer.

```bash
cargo build --release
```

## Commands

Show the instruction sets of the CPU and the speed of each one:

```bash
./target/release/mpx cpu
```

Send all calibrator signals through the complete receiver path, and compare the results:

```bash
./target/release/mpx selftest
```

Measure a file with receiver samples (2.4 MS/s, unsigned 8-bit I/Q). The carrier must be 300 kHz
above the center frequency, or give a different value with `--offset`:

```bash
./target/release/mpx analyze station.cu8
```

`mpx analyze --help` shows all options, for example `--rds2`, `--sca 67` and `--json`.

Until phase 3, you can use the program `rtl_sdr` to receive a station. This example measures
100.0 MHz for 60 seconds and shows the results every 5 seconds. Select a gain that is applicable
to your signal:

```bash
rtl_sdr -f 99700000 -s 2400000 -g 20 - | ./target/release/mpx analyze - --seconds 60 --interval 5
```

Write a test signal to a file:

```bash
./target/release/mpx simulate station station.cu8 --seconds 10
```

The `cs8` format is for a HackRF. **Do not transmit test signals on air.** Use a coaxial cable
and 30 to 40 dB of attenuation between the transmitter and the receiver.

## Accuracy

See [docs/accuracy.md](docs/accuracy.md) for the measured results of the software, and
[docs/measurements.md](docs/measurements.md) for the method and the limits of each measurement.

Results are indicative. They do not replace a measurement with a calibrated instrument.

## Structure

| Directory | Contents |
|---|---|
| `crates/mpx-dsp` | Filters, FM demodulator and other signal processing |
| `crates/mpx-meter` | All measurements, and the RDS decoder |
| `crates/mpx-sim` | Simulator and calibrator with exactly known signals |
| `crates/mpx-cli` | Command line tool `mpx` |

Each time-critical function is written once and compiled for SSE4.2, AVX, AVX2 with FMA, and
AVX-512. At start, the program measures all versions that the CPU can run, and selects the
fastest version of each function.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
