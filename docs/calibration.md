# Calibration

## Input level in dBµV

An RTL-SDR dongle shows only levels relative to the full range of its converter (dBFS). The
calibration with a signal generator changes this into dBµV and dBm at the antenna connector. In a
system with 50 ohms, dBµV = dBm + 107.

You need:

- a signal generator, for example a tinySA Basic (low output, -76 to -6 dBm)
- an attenuator of 10 to 30 dB (recommended, it also decreases errors from impedance mismatch)
- a short 50 ohm cable

**Do not connect more than +10 dBm to the dongle.** The attenuator also gives protection.

1. Let the generator and the dongle become warm for 10 minutes.
2. Connect: generator, attenuator, cable, dongle.
3. Open the screen *Calibration* of the web page. Type the loss of the attenuator and the cable, and the
   uncertainty of the generator. Then press *Start the level calibration*.
4. Set the generator to the frequency and the level that the page shows. Then press *Measure*. Do this
   again until the calibration is complete.

If you set a different level, type it before you press *Measure*.

**Automatic calibration with a tinySA Basic.** The program can set the frequency and the level of the tinySA itself:

1. Install the newest firmware of the tinySA (V1.4418 or newer). Older versions can ignore a command.
2. Connect the *low* connector of the tinySA, the attenuator, the cable and the dongle as in step 2.
3. Connect the USB cable of the tinySA to the computer of the program. Close all other programs that use the tinySA.
4. Type the loss and the uncertainty, and press *Start with the tinySA*.

The program selects the low output without modulation, and sets the external gain of the tinySA to 0 dB. It switches
the output off at the end, and also if you press *Cancel* or if there is an error. If there is no clear signal after
three attempts, the calibration stops. On Fedora, copy the file `60-desvio75.rules` of this version again (see the
[user guide](guide.md)), because it also gives access to the tinySA. The program does not control a tinySA Ultra.

**Exact loss with a NanoVNA.** An attenuator of 30 dB can have an error of 1 dB, and the cable also has a loss.
Each error goes fully into the result. With a NanoVNA, you can measure the loss:

1. Set the range to 88 to 108 MHz, and do the calibration of the NanoVNA (open, short, load, isolation, thru)
   with the cables that you use for the measurement.
2. Connect the attenuator and the cable of the dongle between CH0 and CH1. Read S21 (LOGMAG) at 98 MHz.
3. Type this value without the minus sign as the loss, for example 30.4.

The attenuator must be between the tinySA and the dongle during the full calibration.

Part 1 measures all 29 gain settings with approximately three levels. The first level sets the
absolute value. The program aligns the other levels to it, and shows the step error of the
generator. Part 2 measures the frequency response at 88, 93, 98, 103 and 108 MHz.

### Accuracy

- The absolute error cannot be less than the error of the generator. Type it before the start.
  The displayed uncertainty also includes 1 dB for the method. The tinySA Basic has an uncertainty of 2 dB
  ([specification](https://tinysa.org/wiki/pmwiki.php?n=Main.Specification)), thus the total is 2.2 dB.
- In a simulation with gain errors of 1.5 dB, the method had an error of less than 0.05 dB.
- The calibration uses a tone. It is also correct for FM stations, because an FM signal has a
  constant level. For weak stations, the noise in the channel increases the reading.
- The sensitivity of dongles is different. A very sensitive one can receive too much level from the
  generator at the highest gains. The program then estimates these gains, with an error of some dB. Only weak
  stations need them. Attenuators of 10 and of 30 dB are both
  good for an RTL-SDR Blog V3: in a simulation with its measured values, the program measures 28 or 29 of the
  29 gains.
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

### Automatic measurement

*Find the clock error* in the screen *Calibration* uses the base stations of mobile networks. The standards
permit an error of 0.05 ppm for a large GSM or LTE base station, and up to 0.25 ppm for a small one. The idea
comes from [kalibrate-rtl](https://github.com/steve-m/kalibrate-rtl), but the program has its own method and
also uses LTE, because many countries stop GSM.

1. Let the dongle become warm for 10 minutes.
2. Connect an antenna that receives 700 to 960 MHz. A filter for the FM band blocks these signals.
3. Press *Find the clock error*. The search needs approximately 2 minutes, and interrupts the FM measurements.
4. If the result is green, press *Use this value*.

The program looks for LTE from 717 to 821, 859 to 894 and 925 to 960 MHz, and for GSM from 869 to 894 and 925 to
960 MHz. It measures the six best stations of each network. The result is sure only if two or more of them, and
more than half of all, agree within 0.15 ppm. The search finds clock errors up to 28 ppm from the stored value.
If your dongle has a larger error, type an approximate value first.

The program uses only the synchronization signals of the base stations. It does not decode any data.

| Test | Error of the result |
|---|---|
| Simulated GSM and LTE stations, clock errors from -24 to +25 ppm | Less than 0.02 ppm |
| Simulated weak stations | Less than 0.03 ppm |

The detectors also found the correct channel in two public recordings of real GSM and LTE stations. In a
test of the full search with a real dongle, four GSM and three LTE stations agreed within 0.12 ppm.

### Measurement with a different signal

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
