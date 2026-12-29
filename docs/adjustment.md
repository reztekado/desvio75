# Adjustment with test tones

The screen *Adjustment* helps you to set the output level and the tilt correction of an audio processor
that makes the MPX signal for an exciter. The processor sends a test tone, Desvio75 receives it, and the
page shows the correct value. The names of the settings are those of Stereo Tool.

**The test tones replace the program.** Use a dummy load, the lowest power, or a time when the station is
permitted to send tests. Switch off the pilot and RDS during the tones.

## 1. Output level

1. Select a Bessel tone as the test tone, for example *31189.4 Hz Bessel null*.
2. Change the output level by the value on the page until it shows *The level is correct*. The limit for
   this is 0.02 dB, thus 0.17 kHz.

The program measures the deviation in two independent ways:

- **Demodulated signal:** the amplitude of the tone, not the peak value. Thus noise has almost no effect.
- **Bessel functions:** the levels of the carrier and all sidebands give the modulation index, and the
  frequency of the tone then gives the deviation. This needs no calibration.

At a Bessel null, the carrier line disappears. A spectrum analyzer shows only this one point, but the
program calculates the deviation at each level. If the two results are different by more than 0.5%, the
reception is not good enough.

The tone has the level that the processor uses for 100%. If the limiter or a clipper of the processor
permits higher peaks, the peaks of the program are also higher. After the adjustment, look at the peak
deviation of the normal program with pilot and RDS.

## 2. Tilt correction

A high-pass filter (a resistor and a capacitor) in a sound card or in the exciter makes the flat parts of a
square wave decrease as `e^(-t/RC)`. This makes the peaks of the bass higher, thus the limiter of the
processor cannot control the deviation exactly.

1. Select *Square* as the test tone, with a frequency of 30 to 100 Hz.
2. Type the RC value that is active now, with its sign. If the correction is
   disabled, keep the field empty.
3. Set the RC value from the page in the processor, and type it also on the page.
4. Look at the result. Repeat the steps if necessary.

The program calculates the mean of all periods in 2 s. The reciprocal values of the RC products add, thus:

    1 / RC (new) = 1 / RC (active) + 1 / RC (measured)

The RC value in Stereo Tool goes from −5,000 to −5,000,000 µs, then to *disabled*, and then from +5,000,000
to +5,000 µs. *Disabled* is thus the same as an infinite RC value, and values near it have a very small
effect: 5,000,000 µs changes a square wave of 50 Hz by only 0.2%. The page shows only values in this range.
If the calculated value is between 5,000,000 µs and *disabled*, the page selects the nearest one of the two.

It is not certain that each audio processor uses the same sign. If the first correction makes the tilt
larger, the second measurement shows this, and the page then gives the value with the other sign.

**Limits:**

- *Difference from the shape of an RC filter* above 1% shows that there is more than one filter, or that the
  frequency control (PLL) of the exciter has an effect. One RC value cannot fully correct this.
- The result includes the full path: sound card, exciter and transmitter. The receiver adds no tilt, because
  its demodulator also receives a constant deviation.

At the end, do step 1 again.

## Accuracy

Results of the simulated signals with 8 bits and a C/N of 45 dB in 250 kHz:

| Value | Error |
|---|---|
| Deviation, two methods, 71 to 80 kHz | less than 0.01 kHz |
| RC value 0.4 s | less than 0.1% |
| RC value 3.85 s | approximately 0.1% |

The tests are in `crates/mpx-meter/src/test_tone.rs`. The square wave in the test has noise but no
receiver.
