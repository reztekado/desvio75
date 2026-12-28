# Graphical display

```bash
mpx display 100.0
```

The program shows an address, usually `http://127.0.0.1:8073/`. Open it in Google Chrome. The
measurements operate in the program, and the web page only shows the results. You can close and open
the page at any time. Press Ctrl+C in the terminal to stop the program.

Only this computer has access to the display. The web server uses the address 127.0.0.1 and rejects
requests from web pages of the internet.

| Option | Function |
|---|---|
| `--simulator` | Shows a simulated station. A dongle is not necessary |
| `--port 8080` | Uses a different port |

## Tuning

Type the frequency and press Enter. The decimal point is optional: `1045` is 104.5 MHz. With the arrow
keys, you change the frequency by 0.1 MHz, and with Page Up and Page Down by 1 MHz. The star stores a
frequency.

## Screens

| Screen | Contents |
|---|---|
| Overview | The most important values with their limits. **Expert view** shows all values |
| Spectrum | RF spectrum, its changes over time, and the spectrum of the MPX or audio signals |
| Scope | Oscilloscope with trigger, for the MPX, audio and RDS signals |
| Mask | Spectrum mask of ITU-R SM.1268-5, Annex 1 |
| Statistics | Deviation statistics of ITU-R SM.1268-5, Annex 2, and graphs of up to one hour |
| RDS | All RDS data, group types and raw groups |
| Audio | Loudness (BS.1770-4, EBU R 128), levels, correlation and stereo image |
| Receiver | Load of the converter, quality of the measurement location, and processor |
| Settings | Source, receiver, measurement and sound card. The program stores them |

In the spectrum, scope and mask diagrams, a click sets a marker. Two markers show the difference. A
double click removes them.

## Frequency offset

The dongle is tuned below the station by the frequency offset, and the program moves the station to the
center digitally. With an offset of +600 kHz and a station at 104.5 MHz, the dongle is tuned to
103.9 MHz. The default is +300 kHz.

- The offset can be from -850 to +850 kHz with the standard channel filter of 300 kHz.
- With values from -200 to +200 kHz, the center of the receiver is in the channel. Its DC error can
  then disturb the measurement.
- The filter in the receiver chip is not flat at a large offset (0.4 dB between 450 and 750 kHz). The
  program corrects this.

In the command line, use `mpx measure 104.5 --offset 600`.

## Audio output

The program plays the audio itself, through PipeWire on Linux and WASAPI on Windows. The sound does
not go through the browser. Select the output in *Settings*.

The input for an MPX signal is different: on Linux, the program reads the sound card hardware directly.
PipeWire usually converts its inputs to 48 kHz, which removes the stereo and RDS parts of the signal.
No other program can use this input during the measurement.

## Notes

- **Mask:** the standard needs three measurements of 5 minutes and a signal that is 50 dB above the
  noise. The 8-bit converter of an RTL-SDR usually cannot give 50 dB. The result is then only an
  indication. The detector *Swept* simulates the analyzer of the standard. *Real-time* sees all short
  peaks and is stricter. A slow test tone with exactly 75 kHz deviation is 0.5 dB above the mask, which
  starts at 74 kHz.
- **C/N:** this is an estimate from the noise in the RDS band. In the simulation, its error is less
  than 1.5 dB.
- **Loudness:** 0 LUFS refers to a 1 kHz sine wave with 75 kHz deviation in both channels after the
  de-emphasis. This is not the loudness in the studio.
- **MPX power:** the limit of 0 dBr is a part of ITU-R BS.412. Not all countries use it.
