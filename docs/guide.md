# User guide

Desvio75 measures FM broadcast stations with an RTL-SDR dongle. The program operates in a terminal window, and
a web page on your computer shows all results. This guide goes from the zip file to the first
report. The other documents explain each function in detail.

## 1. What you need

- A computer with Windows 10 or 11 (64 bits), or a supported version of Fedora (x86-64).
- An RTL-SDR dongle. The program was tested with the RTL-SDR Blog V3.
- An FM antenna. For exact results, use a place with a strong signal and few reflections.
- A new version of Chrome, Edge, Firefox or Safari.

You can try the program without a dongle: see step 4.

## 2. Prepare the program

An installation is not necessary. Extract the zip file into a directory where you can write, for example in your home
directory or on a USB flash drive. The program keeps all its data in this directory.

### Windows

1. Extract `desvio75-windows.zip`. The program has no digital signature, thus Windows can show a warning at the first
   start. Compare the SHA-256 value of the zip file with `SHA256SUMS` before you continue.
2. Connect the dongle.
3. Install the WinUSB driver with [Zadig](https://zadig.akeo.ie): select *Options > List All Devices*, then
   *Bulk-In, Interface (Interface 0)* and *WinUSB*, and press the button to install. You do this one time.

### Fedora

1. Extract the zip file for your Fedora version, for example `desvio75-fedora-43.zip`.
2. Open a terminal in the new directory, and permit the access to the dongle. You do this one time:

   ```bash
   sudo cp 60-desvio75.rules /etc/udev/rules.d/
   ```

   ```bash
   sudo udevadm control --reload-rules
   ```

3. Connect the dongle. If it was connected before, disconnect it and connect it again.

## 3. Start the program

On Windows, double-click `desvio75.exe`. On Fedora, type this in a terminal in the directory of the program:

```bash
./desvio75
```

The window shows the address of the web page:

    Open this address in your browser: http://127.0.0.1:8073/

Open this address, and press **▶ Start** at the top of the page to start the measurements. The window must stay
open, because the measurements operate there. You can close the web page at any time. Press **Q** in the window to stop the program.

## 4. First measurement

1. Type the frequency at the top left, for example `104.5`, and press Enter.
2. Look at the color of the frequency in the screen *Monitor*. Green is good reception. With yellow, the peak
   deviation reads too high. With red, do not use the results: move the antenna.
3. Wait one minute. The MPX power needs this time.

**Without a dongle:** open *Settings*, select the source *Simulator*, and press *Apply*.

These are the most important values:

| Value | Usual limit | Meaning |
|---|---|---|
| Peak deviation | 75 kHz (100%) | Too high: the station disturbs other stations. The uncertainty is 2 kHz |
| Pilot | 6.0 to 7.5 kHz, 19000 ± 2 Hz | Receivers need it for stereo |
| RDS | 1.0 to 7.5 kHz | Level of the data signal |
| MPX power | 0 dBr, only in some countries | Mean energy of the signal in 60 s |
| C/N | 40 dB or more | Quality of the reception, not of the station |

Green is surely inside the limit, yellow is near it or not sure, and red is surely outside. The document
[Web page](display.md) explains all screens and controls.

## 5. Get exact results

Do these steps before you use the results for a decision:

1. Let the dongle become warm for 10 minutes.
2. Open *Dongle* and correct all problems in the list *Results*. *Test all gains* finds the best gain for the station.
3. Open *Receiver*. The location must be suitable. If there are too many reflections, move the antenna.
4. Open *Calibration* and find the clock error of the dongle. Without this, the carrier frequency has an uncertainty
   of 300 Hz.
5. If you need the input level in dBµV, do the level calibration with a signal generator.

See [Calibration](calibration.md) for steps 4 and 5.

## 6. Make a report

1. Open *Report*. Select the limits, ANATEL or ITU-R, and type the data of the station.
2. Use 15 minutes or more, and click *Start the inspection*. Do not change the station during this time.
3. At the end, download the PDF.

*Not sure* is not an error of the station: the value is too near to the limit for a sure decision, or the
reception was not good enough. See [Report](report.md).

## 7. Other functions

| You want to | Screen | Document |
|---|---|---|
| Find all stations, or a station without a license | *Scan* | [Scan and harmonics](scan.md) |
| Measure day and night, also many stations | *Logger* | [Logger and alarms](monitoring.md) |
| Get an email when a station fails | *Alarms* | [Logger and alarms](monitoring.md) |
| Record the audio, the MPX signal or the receiver samples | *Recorder* | [Recordings and condition](recording.md) |
| Find the cause of a problem | *Condition* | [Recordings and condition](recording.md) |
| Set the output level of an audio processor | *Adjustment* | [Adjustment](adjustment.md) |
| Send the RDS data to an encoder | *RDS* | [RDS encoders](uecp.md) |
| Open the page on a different computer | *Remote* | [Remote access](remote.md) |
| Know the method or the accuracy of a value | | [Measurements](measurements.md), [Accuracy](accuracy.md) |

## 8. Your data

All settings and calibrations are in the file `desvio75-settings.json` in the directory of the program. The reports,
logs and recordings are in the directories `desvio75-reports`, `desvio75-logs` and `desvio75-recordings` beside it.

To make a backup, stop the program and copy these files and directories.

## 9. Update and remove

- **Update:** stop the program, and replace the program file and the documents with those of the new zip file. Your data
  stay. You can also use the screen *Remote*. See [Remote access and update](remote.md).
- **Remove:** delete the directory. This also deletes your data. On Fedora, delete also
  `/etc/udev/rules.d/60-desvio75.rules`.

## 10. Problems

| Problem | Solution |
|---|---|
| *There is no RTL-SDR dongle* | Connect the dongle again, and use a different USB port. On Windows, install the driver with Zadig. On Fedora, copy the file `60-desvio75.rules` first (step 2) |
| The dongle is there, but it does not open | Close other programs that use the dongle, for example SDR++ |
| *Port 8073: …* at the start | The program operates already, or a different program uses the port. Start it with the option `--port 8080` |
| The page does not open | Look at the address in the window. It starts with `http`, not `https`. The window must stay open |
| The frequency is red or yellow | The signal is weak. Use a better antenna or a different place |
| The peak deviation is much too high | Look at the C/N, the reflections and the converter level in *Receiver*. Noise and overload increase the peaks |
| Lost samples | Connect the dongle directly to the computer, without a hub. Close programs that need much processor time |
| No sound | On the computer with the program, you hear the audio from its audio output: look at *Audio output* in *Settings*. On other computers, the browser plays the audio |
| The program cannot write its settings | Move the directory of the program to a place where you can write |

To test the program itself, type `./desvio75 selftest` in a terminal. All lines with a result must show *PASS*.

The results are indicative. They do not replace a measurement with a calibrated instrument.
