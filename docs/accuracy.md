# Accuracy of the software

These results show only the errors of the software. They use simulated signals with exactly known
values. The errors of a real receiver, the antenna and the propagation path are not included.

## Signal path

1. Receiver samples at 2.4 MS/s, with the carrier 300 kHz from the center. Thus the DC error of
   the receiver is not in the channel. This distance is a setting (*Frequency offset*). The simulated
   results are the same from −850 to +850 kHz, but a real dongle can be better with a different value.
2. Frequency shift and first filter, to 1.2 MS/s.
3. Channel filter with linear phase, to 600 kS/s.
4. FM demodulator: phase difference between adjacent samples. A phase difference is the mean
   frequency during one sample, which decreases high frequencies. For example, 57 kHz reads 1.5%
   too low.
5. MPX filter to 300 kS/s. It also corrects the error of step 4.
6. Peak detection: interpolation by 4, then a parabola through three samples.

The filters have a design attenuation of 90 dB.

## Test signals

The simulator integrates the MPX signal with Simpson's rule, thus the FM phase is continuous as in
a real transmitter. The correct peak values come from the signal equation. For 1, 5 and 10 kHz in
the left channel, they agree with the values in the manual of the Belar FMCS-1 modulation monitor
(95.7%, 96.4% and 96.5%). For 15 kHz the manual gives 95.9%, and the signal equation gives 96.31%.

## Measured results

| Measurement | Result |
|---|---|
| MPX frequency response, 30 Hz to 100 kHz, widest filter | Error less than 0.01% |
| Total peak of all calibrator signals, widest filter | Error 0.01% of 75 kHz or less |
| Total peak with a simulated 8-bit converter, default filter | Error 0.2% of 75 kHz or less |
| Stereo separation of the path, 1 to 15 kHz, default filter | 84 dB or more |

### Complete measurements

These tests use the simulated 8-bit converter, unless the table shows something different.

| Measurement | Correct value | Result |
|---|---|---|
| MPX power, sine wave with 19 kHz deviation (no converter) | 0 dBr | 0.000 dBr |
| Pilot level, C/N 45 dB | 6750 Hz | 6749.6 Hz |
| Pilot frequency, C/N 45 dB | 19 000 Hz | 18 999.9994 Hz |
| RDS level, C/N 45 dB | 3000 Hz | 3005 Hz |
| RDS level, C/N 25 dB | 3000 Hz | 3003 Hz |
| RDS phase | 90° | 89.9° |
| Stereo separation with the decoder, 1 to 15 kHz | - | 66 dB or more |
| Stereo separation, ideal converter | - | 87 dB or more |
| Channel response of an echo (5 µs, 10%), ideal converter | 9.95% | 9.97% |
| Reflection gradient of the same echo | 0.314 %/kHz | 0.304 to 0.313 %/kHz |
| Synchronous AM of 1% AM, ideal converter | -40.00 dB | -40.00 dB |

The noise of the receiver increases all peak values. With a C/N of 20 dB, a tone with 100%
modulation shows these values:

| Detector | Reading |
|---|---|
| Instant | 121% |
| 125 µs | 109% |
| 1 ms | 105% |
| 125 µs, limited to 60 kHz | 104% |

The table shows the error for different values of the C/N in 200 kHz. The signals are the simulated
station and a 1 kHz tone with 100% modulation, with the detector *Instant* and the standard channel filter.
The larger error of the two signals is shown. The pilot and RDS errors are those of the station.

| C/N | Peak deviation to 100 kHz | Peak deviation to 60 kHz | MPX power | Pilot | RDS level | RDS blocks with errors |
|---|---|---|---|---|---|---|
| 45 dB | +0.9 kHz | +0.4 kHz | 0.0 dB | 0 Hz | +3 Hz | 0% |
| 40 dB | +1.6 kHz | +0.7 kHz | 0.0 dB | 0 Hz | +3 Hz | 0% |
| 30 dB | +5.3 kHz | +2.4 kHz | 0.0 dB | 0 Hz | +4 Hz | 0% |
| 25 dB | +9.6 kHz | +4.4 kHz | +0.1 dB | +1 Hz | +5 Hz | 0% |
| 20 dB | +17.4 kHz | +7.9 kHz | +0.2 dB | +1 Hz | +8 Hz | 0% |
| 15 dB | +32.0 kHz | +14.5 kHz | +0.8 dB | +2 Hz | +18 Hz | 13% |
| 12 dB | +64.7 kHz | +26.4 kHz | +1.4 dB | +2 Hz | +36 Hz | 62% |

Each peak is the mean of the highest peaks in 12 separate seconds. The noise is random, thus one single
second can have a different error: with a low C/N, the difference can be 20%. The highest peak of a long
measurement is also higher than these values.

An ideal 8-bit converter is better than a real RTL-SDR, which also has noise, phase noise and
non-linear errors.

### Highest C/N with an RTL-SDR Blog V3

J. Ackermann [measured this dongle at 144.2 MHz](https://blog.febo.com/?p=267). His noise values for 500 Hz
give the highest possible C/N, if the converter peak is at -5 dBFS as with the automatic gain:

| Gain | Highest C/N in 200 kHz |
|---|---|
| 0 to 33 dB | 46 dB |
| 42 dB | 43 dB |
| 50 dB | 40 dB |

A separate laboratory test of this dongle at 145 MHz (*Evaluation of SDR Boards and Toolchains*, A. Csete and
S. Christiansen, SDR Makerspace, 2020) agrees: its dynamic range of 70 to 74 dB in 500 Hz is 44 to 48 dB in
200 kHz.

This test also shows that the noise can increase before the converter is at its limit. The input levels for
3 dB more noise are 4 to 8 dB lower than the levels for the converter limit in the first test. The two tests
used different dongles, thus this is not sure. *Test all gains* in the screen *Dongle* shows the best gain for
your dongle and station.

Thus a real measurement has always some noise: with a strong station and this dongle, the peak deviation is
approximately 1 kHz too high at 100 kHz bandwidth. Other strong stations in the range of the receiver need a
part of the converter range, and the C/N is then lower. The simulated dongle of the program uses these
measured values.

## Effect of the channel filter

A narrow channel filter removes the outer sidebands and decreases the peaks. The table shows the
total peak in percent of 75 kHz.

| Signal | Correct | 200 kHz | 250 kHz | 300 kHz | 400 kHz |
|---|---|---|---|---|---|
| 1 kHz left, 90% | 95.76 | 93.38 | 95.25 | 95.71 | 95.76 |
| 10 kHz left, 90% | 96.46 | 92.52 | 95.77 | 96.37 | 96.46 |
| 31.185 kHz mono, 100% | 100.00 | 93.47 | 98.40 | 99.82 | 100.00 |

Thus the default value is 300 kHz. Use a lower value only if there is a strong adjacent station.

## How to repeat the tests

```bash
cargo test --workspace -- --nocapture
```

The table for the C/N needs more time, thus it is a separate test:

```bash
cargo test -p mpx-meter --test noise -- --ignored --nocapture
```

The limits of the tests are the values in this document or are near to them. Thus the automatic build stops
if a change makes the program less accurate. The results are the same with all instruction sets (portable,
SSE4.2, AVX, AVX2 and AVX-512). The values of the test tones are in [adjustment.md](adjustment.md).
