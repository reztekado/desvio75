# MPX analyzer

Software for measurements on FM broadcast signals with an RTL-SDR Blog V3 receiver.
The main goals are accuracy first, then speed. The targets are Fedora 44/45 and Windows 10/11.

**Status: phase 4 of 6.** The graphical display and all measurements operate with an RTL-SDR dongle, a
sound card, a file or a simulated station. The measurements were tested with an RTL-SDR Blog V3. The
level calibration was tested only with a simulated dongle.

| Phase | Contents | Status |
|---|---|---|
| 1 | Signal processing library, simulator, calibrator, CI | Done |
| 2 | Deviation statistics, pilot, MPX power, stereo, RDS, RDS2, SCA, reflections | Done |
| 3 | RTL-SDR driver, file and sound card input, dBµV calibration | Done |
| 4 | Web page with all measurements, settings and calibration | Done |
| 5 | Band scan, logger, alarms, reports, recording, server mode | - |
| 6 | Fedora and Windows packages, user guide | - |

## Download

These files always contain the newest version that passed all tests:

- [Fedora 45](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-fedora-45.tar.gz)
- [Fedora 44](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-fedora-44.tar.gz)
- [Windows 10/11](https://github.com/reztekado/mpx/releases/download/latest-build/mpx-windows.zip)

On Fedora, unpack the file and start the program:

```bash
tar -xzf mpx-fedora-45.tar.gz && ./mpx-fedora-45/mpx
```

**Portable use:** the program keeps all its data in one file, `mpx-settings.json`, in its own directory:
settings, calibrations and stored frequencies. You can keep the directory on a USB flash drive. For a new
version, replace the program and keep this file.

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

## Start

```bash
./target/release/mpx
```

The program shows the address of its web page, usually `http://127.0.0.1:8073/`. It does not open a
browser. Open the address yourself. Press **Q** in the terminal to stop the program.

All settings, the calibration and the selection of the source are on the web page. See
[docs/display.md](docs/display.md) and [docs/calibration.md](docs/calibration.md). To try the program without
a dongle, select the source *Simulator* in *Settings*.

| Option | Function |
|---|---|
| `--port 8080` | Uses a different port |
| `--settings FILE` | Uses a different settings file, for example if the directory of the program is read-only |
| `--simd avx` | Uses one instruction set for all functions |

## Test commands

Show the instruction sets of the CPU and the speed of each one:

```bash
./target/release/mpx cpu
```

Send all calibrator signals through the complete receiver path, and compare the results:

```bash
./target/release/mpx selftest
```

Write a test signal to a file. You can measure it with the source *File*:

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
| `crates/mpx-input` | Receiver control, calibration, sound card and files |
| `crates/mpx-server` | Web page, its server, audio output and the settings file |
| `crates/mpx-rtlsdr` | RTL-SDR Blog driver (C) with a safe interface |
| `crates/mpx-sim` | Simulator and calibrator with exactly known signals |
| `crates/mpx-cli` | The program `mpx` |

Each time-critical function is written once and compiled for SSE4.2, AVX, AVX2 with FMA, and
AVX-512. At start, the program measures all versions that the CPU can run, and selects the
fastest version of each function.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE). The RTL-SDR driver in `crates/mpx-rtlsdr/vendor` has the
licence GPL-2.0-or-later. The program also contains libusb (LGPL-2.1-or-later).
