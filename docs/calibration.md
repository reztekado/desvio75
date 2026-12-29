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
3. Open the screen *Calibration* of the web page. Type the loss of the attenuator and the cable, and the
   uncertainty of the generator. Then press *Start the level calibration*.
4. Set the generator to the frequency and the level that the page shows. Then press *Measure*. Do this
   again until the calibration is complete.

If you set a different level, type it before you press *Measure*.

Part 1 measures all 29 gain settings with approximately three levels. The first level sets the
absolute value. The program aligns the other levels to it, and shows the step error of the
generator. Part 2 measures the frequency response at 88, 93, 98, 103 and 108 MHz.

### Accuracy

- The absolute error cannot be less than the error of the generator. Type it before the start.
  The displayed uncertainty also includes 0.5 dB for the method.
- In a simulation with gain errors of 1.5 dB, the method had an error of less than 0.05 dB.
- The calibration uses a tone. It is also correct for FM stations, because an FM signal has a
  constant level. For weak stations, the noise in the channel increases the reading.
- The sensitivity of dongles is different. A very sensitive one can receive too much level from the
  generator at the highest gains. The program then estimates these gains, with an error of some dB. Only weak
  stations need them. The attenuator of 10 dB is a good value for all dongles.
- Do not trust a single level too much: [measurements of an R820T dongle at 1 GHz](https://simonsdialogs.com/2014/09/r820t-rtl2832u-sdr-usb-stick-using-it-as-a-poor-mans-spectrum-analyzer-level-linearity-level-accuracy/)
  show that a change of 10 dB at the input can give a change of only 9.3 dB with the lowest gain, and 9.9 dB
  with the highest gain. The calibration measures each gain with a converter level of -25 to -2 dBFS. The
  automatic gain keeps the level in this range, thus this error is usually less than 1 dB. With a fixed gain and
  a very low converter level, it can be larger.
- Outside the calibrated frequencies (with a margin of 2 MHz), or with a gain that was not
  measured, the program shows "estimated".

### Use

The program uses the calibration automatically. If there is an attenuator or a cable before the dongle
during the measurements, type its loss in *Settings*. The result is then the level at the input of the
attenuator or cable.

## Clock error

The clock error changes the carrier offset (1 ppm is 100 Hz at 100 MHz) and the measured pilot
frequency. A clock that is too slow has a negative error, and stations appear at a frequency that is
too high. If you know the error, type it in the screen *Calibration*, for example -2. The program uses it
immediately.

The tuner can set its frequency only in steps of approximately 30 Hz near 100 MHz. The program
calculates the real frequency and corrects the difference. This calculation is available for the
tuners R820T, R820T2 and R828D.

If you have a signal with a very accurate frequency, tune to it. The screen *Calibration* shows the clock
error that this signal gives, as a mean of up to 20 s. *Use this value* stores it.

The data sheet of the RTL-SDR Blog V3 has an initial error of 0 to 2 ppm, and a change of 0.5 to 1 ppm with the
temperature. Thus the report uses an uncertainty of 1 ppm after a calibration, and 3 ppm without one.

Many FM stations and simple generators are less accurate than the dongle. Do not use them for this
calibration.

## Profiles

The program stores the calibration for each serial number in its settings file, `desvio75-settings.json`.

Many dongles have the same serial number (`00000001`). If you use more than one of them, give each
one a name in *Settings*, *Calibration profile*.
