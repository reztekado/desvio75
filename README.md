# MPX analyzer

Software for measurements on FM broadcast signals with an RTL-SDR Blog V3 receiver.
The main goals are accuracy first, then speed. The targets are Fedora 44/45 and Windows 10/11.

**Status: phase 4 of 6.** The graphical display and all measurements operate with an RTL-SDR dongle, a
sound card or a simulated station. The `measure`
command was tested with an RTL-SDR Blog V3. The level calibration was tested only with a simulated
dongle.

| Phase | Contents | Status |
|---|---|---|
| 1 | Signal processing library, simulator, calibrator, CI | Done |
| 2 | Deviation statistics, pilot, MPX power, stereo, RDS, RDS2, SCA, reflections | Done |
| 3 | RTL-SDR driver, file and sound card input, dBµV calibration | Done |
| 4 | Display in Google Chrome | Done |
| 5 | Band scan, logger, alarms, reports, recording, server mode | - |
| 6 | Fedora and Windows packages, user guide | - |

## Download

These files always contain the newest version that passed all tests:

- [Fedora 45](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-fedora-45.tar.gz)
- [Fedora 44](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-fedora-44.tar.gz)
- [Windows 10/11](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-windows.zip)

On Fedora, unpack the file and start the program:

```bash
tar -xzf mpx-fedora-45.tar.gz && ./mpx-fedora-45/mpx --version
```

The examples below use `./target/release/mpx`, which is the program after a build on your computer.
With a downloaded file, use the program in its directory.

## Build

You need Rust 1.94 or newer and a C compiler. On Fedora, install these packages:

```bash
sudo dnf install cargo gcc alsa-lib-devel pipewire-devel clang-devel
```

On Windows, install the Visual Studio Build Tools. Then build the program:

```bash
cargo build --release
```

The build includes the RTL-SDR Blog driver and libusb. Other RTL-SDR packages are not necessary.

## Prepare the dongle

**Linux:** permit the access to the dongle, then connect it again:

```bash
sudo cp packaging/linux/60-mpx-rtlsdr.rules /etc/udev/rules.d/
```

In the downloaded file, `60-mpx-rtlsdr.rules` is next to the program.

```bash
sudo udevadm control --reload-rules
```

The program stops the television driver of Linux automatically.

**Windows:** install the WinUSB driver with [Zadig](https://zadig.akeo.ie). Select
*Options > List All Devices*, then *Bulk-In, Interface (Interface 0)* and *WinUSB*.

## Graphical display

Start the display and tune to 100.0 MHz:

```bash
./target/release/mpx display 100.0
```

The program shows an address, usually `http://127.0.0.1:8073/`. Open it in Google Chrome. Press Ctrl+C
in the terminal to stop the program. The option `--simulator` shows a simulated station.
[docs/display.md](docs/display.md) describes the screens.

## Commands

Show the instruction sets of the CPU and the speed of each one:

```bash
./target/release/mpx cpu
```

Send all calibrator signals through the complete receiver path, and compare the results:

```bash
./target/release/mpx selftest
```

Show the connected dongles:

```bash
./target/release/mpx devices
```

Measure a station on 100.0 MHz, and show the results every 5 seconds. The program selects the best
gain at the start:

```bash
./target/release/mpx measure 100.0 --interval 5
```

Without a dongle, you can use a simulated one:

```bash
./target/release/mpx measure 100.0 --device sim --seconds 12
```

Calibrate the input level in dBµV with a signal generator (see
[docs/calibration.md](docs/calibration.md)):

```bash
./target/release/mpx calibrate level --loss 10
```

Measure an MPX signal from a sound card with 192 kHz, or from a WAV file. The value `--full-scale` is
the deviation in kHz for the full range:

```bash
./target/release/mpx sound-card --full-scale 90 --interval 5
```

```bash
./target/release/mpx analyze recording.wav --full-scale 75
```

Measure a file with receiver samples (2.4 MS/s, unsigned 8-bit I/Q). The carrier must be 300 kHz
above the center frequency, or give a different value with `--offset`:

```bash
./target/release/mpx analyze station.cu8
```

The option `--help` shows all options of a command, for example `--rds2`, `--sca 67` and `--json`.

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
| `crates/mpx-input` | Receiver control, level calibration, sound card and WAV files |
| `crates/mpx-server` | Graphical display and its web server |
| `crates/mpx-rtlsdr` | RTL-SDR Blog driver (C) with a safe interface |
| `crates/mpx-sim` | Simulator and calibrator with exactly known signals |
| `crates/mpx-cli` | Command line tool `mpx` |

Each time-critical function is written once and compiled for SSE4.2, AVX, AVX2 with FMA, and
AVX-512. At start, the program measures all versions that the CPU can run, and selects the
fastest version of each function.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE). The RTL-SDR driver in `crates/mpx-rtlsdr/vendor` has the
licence GPL-2.0-or-later. The program also contains libusb (LGPL-2.1-or-later).
