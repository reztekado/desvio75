# Calibration

## Input level in dBµV

An RTL-SDR dongle shows only levels relative to the full range of its converter (dBFS). The
calibration with a signal generator changes this into dBµV and dBm at the antenna connector. In a
system with 50 ohms, dBµV = dBm + 107.

You need:

- a signal generator, for example a tinySA Basic (low output, -76 to -6 dBm)
- an attenuator of 10 dB (recommended, it also decreases errors from impedance mismatch)
- a short 50 ohm cable

**Do not connect more than +10 dBm to the dongle.** The attenuator also gives protection.

1. Let the generator and the dongle become warm for 10 minutes.
2. Connect: generator, attenuator, cable, dongle.
3. Start the calibration with the loss of the attenuator and the cable:

   ```bash
   mpx calibrate level --loss 10.2 --uncertainty 2
   ```

4. Follow the instructions. The program tells you which level and frequency to set.

Part 1 measures all 29 gain settings with approximately three levels. The first level sets the
absolute value. The program aligns the other levels to it, and shows the step error of the
generator. Part 2 measures the frequency response at 88, 93, 98, 103 and 108 MHz.

### Accuracy

- The absolute error cannot be less than the error of the generator. Type it with `--uncertainty`.
  The displayed uncertainty also includes 0.5 dB for the method.
- In a simulation with gain errors of 1.5 dB, the method had an error of less than 0.05 dB.
- The calibration uses a tone. It is also correct for FM stations, because an FM signal has a
  constant level. For weak stations, the noise in the channel increases the reading.
- Outside the calibrated frequencies (with a margin of 2 MHz), or with a gain that was not
  measured, the program shows "estimated".

### Use

`mpx measure` uses the calibration automatically. If there is an attenuator or a cable before the
dongle, type its loss. The result is then the level at the input of the attenuator or cable:

```bash
mpx measure 100.0 --loss 10.2
```

## Clock error

The clock error changes the carrier offset (1 ppm is 100 Hz at 100 MHz) and the measured pilot
frequency. A clock that is too slow has a negative error, and stations appear at a frequency that is
too high. If you know the error, store it. This example is for -2 ppm:

```bash
mpx calibrate clock -2
```

The tuner can set its frequency only in steps of approximately 30 Hz near 100 MHz. The program
calculates the real frequency and corrects the difference. This calculation is available for the
tuners R820T, R820T2 and R828D.

If you have a signal with a very accurate frequency, you can measure the error:

```bash
mpx calibrate frequency 100.0
```

Many FM stations and simple generators are less accurate than the dongle. Do not use them for this
calibration.

## Profiles

The program stores the calibration for each serial number:

- Linux: `~/.config/mpx/receivers/`
- Windows: `%APPDATA%\mpx\receivers\`

Many dongles have the same serial number (`00000001`). If you use more than one of them, give each
one a name with `--profile`. `mpx calibrate show NAME` shows the stored values.
