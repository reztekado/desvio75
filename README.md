# Desvio75

**FM modulation monitor.** Software for measurements on FM broadcast signals with an RTL-SDR Blog V3 receiver.
The main goals are accuracy first, then speed. The targets are all supported Fedora versions and Windows 10/11.

**Status: all 6 phases are complete.** The graphical display and all measurements operate with an RTL-SDR dongle, a
sound card, a file or a simulated station. The measurements were tested with an RTL-SDR Blog V3. The
level calibration was tested only with a simulated dongle.

| Phase | Contents | Status |
|---|---|---|
| 1 | Signal processing library, simulator, calibrator, CI | Done |
| 2 | Deviation statistics, pilot, MPX power, stereo, RDS, RDS2, SCA, reflections | Done |
| 3 | RTL-SDR driver, file and sound card input, dBµV calibration | Done |
| 4 | Web page with all measurements, settings and calibration | Done |
| 5 | Remote access and inspection reports | Done |
| | Band scan with station names, search for harmonics | Done |
| | Logger for 50 stations, alarms by email, SNMP and syslog | Done |
| | Recording, condition of the signal, comparison, ERP estimate | Done |
| | Adjustment of the output level and the tilt with test tones | Done |
| | RDS data for encoders (UECP) | Done |
| 6 | Fedora and Windows packages, user guide | Done |

## Use

Start with the [user guide](docs/guide.md). It explains the installation, the first measurement and the solution of
problems. The program also shows it: click *Guide* at the top of the web page.

| File | Installation |
|---|---|
| `desvio75-….fc43.x86_64.rpm` | Package for Fedora 43. There is one for each supported version |
| `desvio75-windows-setup.exe` | Installer for Windows |
| `desvio75-fedora-….tar.gz`, `desvio75-windows.zip` | Without an installation |

**Portable use:** the program keeps all its data in one file, `desvio75-settings.json`, in its own directory:
settings, calibrations and stored frequencies. You can keep the directory on a USB flash drive. For a new
version, replace the program and keep this file. Only the Fedora package uses a different directory,
`~/.local/share/desvio75`, because users cannot write into the directory of the program.

The examples below use `./target/release/desvio75`, which is the program after a build on your computer.

## Build

You need Rust 1.94 or newer and a C compiler. On Fedora, install these packages:

```bash
sudo dnf install cargo gcc alsa-lib-devel pipewire-devel clang-devel cmake
```

On Windows, install the Visual Studio Build Tools. Then build the program:

```bash
cargo build --release
```

The build includes the RTL-SDR Blog driver and libusb. Other RTL-SDR packages are not necessary.

The program file contains all its libraries. It needs only the basic files of the operating system. On Linux, the
sound system (PipeWire or ALSA) is optional: the program opens it when you use the speaker or a sound card input. Without
it, you can listen in the browser. A test checks this for each build.

## Prepare the dongle

**Linux:** the Fedora package does this. Without the package, permit the access to the dongle, then connect it again:

```bash
sudo cp packaging/linux/60-desvio75.rules /etc/udev/rules.d/
```

In the downloaded file, `60-desvio75.rules` is next to the program.

```bash
sudo udevadm control --reload-rules
```

The program stops the television driver of Linux automatically.

**Windows:** install the WinUSB driver with [Zadig](https://zadig.akeo.ie). Select
*Options > List All Devices*, then *Bulk-In, Interface (Interface 0)* and *WinUSB*.

## Start

```bash
./target/release/desvio75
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
./target/release/desvio75 cpu
```

Send all calibrator signals through the complete receiver path, and compare the results:

```bash
./target/release/desvio75 selftest
```

Write a test signal to a file. You can measure it with the source *File*:

```bash
./target/release/desvio75 simulate station station.cu8 --seconds 10
```

The `cs8` format is for a HackRF. **Do not transmit test signals on air.** Use a coaxial cable
and 30 to 40 dB of attenuation between the transmitter and the receiver.

## Accuracy

See [docs/accuracy.md](docs/accuracy.md) for the measured results of the software, and
[docs/measurements.md](docs/measurements.md) for the method and the limits of each measurement. The
inspection of a station with a PDF report is in [docs/report.md](docs/report.md), and the scan of the band
in [docs/scan.md](docs/scan.md). For permanent operation, see
[docs/monitoring.md](docs/monitoring.md), and for recordings and the condition of the signal,
[docs/recording.md](docs/recording.md). The adjustment of a transmitter with test tones is in
[docs/adjustment.md](docs/adjustment.md), and the transmission of the RDS data to an encoder in
[docs/uecp.md](docs/uecp.md).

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
| `crates/mpx-cli` | The program `desvio75` |

Each time-critical function is written once and compiled for SSE4.2, AVX, AVX2 with FMA, and
AVX-512. At start, the program measures all versions that the CPU can run, and selects the
fastest version of each function.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE). The RTL-SDR driver in `crates/mpx-rtlsdr/vendor` has the
licence GPL-2.0-or-later. The program also contains libusb (LGPL-2.1-or-later).
