# Measurements

All deviations are peak values. 100% is 75 kHz. The first results are available after
approximately 1.3 seconds, when the carrier offset is known.

## Carrier offset

The mean frequency of the demodulated signal. The accuracy is that of the receiver clock: 1 ppm is
100 Hz at 100 MHz.

## Deviation

- **1 s reading:** the second highest value of the last 20 blocks of 50 ms. Thus one interference
  pulse has no effect.
- **Average and minimum:** mean and lowest block peak of the last second.
- **True peaks:** highest positive and negative value of the last second, without a detector.
- **Detector:** the default is `instant`, which shows the true peaks. The slower detectors
  (125 µs to 1 ms) decrease the effect of noise. They read a single tone correctly, but they read
  the short peaks of a stereo signal too low.
- **Highest frequency:** the slider *Measure deviation up to* sets it from 60 to 100 kHz. The default
  is 100 kHz, the full MPX signal without a filter. A lower value decreases the effect of noise, but
  it also removes the subcarriers above it. 60 kHz includes RDS. The slider changes the readings, the
  true peaks and the statistics.
- **Statistics:** ITU-R SM.1268-5 permits that 0.0001% of the samples are above 77 kHz (75 kHz and
  2 kHz of uncertainty). The measurement must have a duration of 15 minutes or more.

## MPX power

ITU-R BS.412 and SM.1268-5: the mean power of the full MPX signal during 60 s, relative to a sine
wave with a deviation of 19 kHz. The window moves in steps of 1 s. During the first 60 s, the
program shows the mean value of the available time.

## Pilot

Level, frequency and amplitude modulation. Below 0.5 kHz, the program shows that there is no pilot.

**Pilot AM** shows clipping of the full MPX signal after the stereo generator (composite clipper), or multipath reception.
In a simulation with noise and tones as the program, a clipper at 75 kHz gives these values:

| Peak of the signal before the clipper | Pilot AM | Pilot level |
|---|---|---|
| No clipping | 0.01% | 6.75 kHz |
| Approximately 90 kHz | 0.3% | 6.75 kHz |
| 107 kHz | 1.7% | 6.74 kHz |
| 133 kHz | 6.7% | 6.64 kHz |
| 175 kHz | 21% | 6.21 kHz |

A clipper that protects the pilot does not change it, thus a low value is no proof that there is no clipping. Noise also
increases the value: 0.5% with a C/N of 40 dB and 1.7% with 30 dB. An echo of 5 µs gives 1.7% with an amplitude of 10%,
and 3.2% with 20%.

## Stereo

L, R, (L+R)/2 and (L-R)/2: peak deviation without de-emphasis, and RMS levels in dB relative to a
sine wave with a deviation of 75 kHz.

- **L/R difference:** this is the separation only if the station sends a test signal in one channel.
- **Sum/difference:** this is the crosstalk only if the station sends a test signal in one of them.
- **38 kHz phase:** phase of the subcarrier relative to the pilot. The correct value is 0°.
- **Remaining carrier:** level of the 38 kHz subcarrier, which must be suppressed.

## RDS and RDS2

- **Level:** the program measures the RMS value without the noise, and multiplies it by the crest
  factor. The default is the theoretical value 1.444. The value 1.51 (*RDS crest factor* in *Settings*) comes from
  the project [sdrpp-mpx-analyzer](https://github.com/mrwish7/sdrpp-mpx-analyzer), which compared
  real encoders with reference instruments.
- **Phase:** relative to the third harmonic of the pilot. IEC 62106 permits 0° (in phase) or 90° (in
  quadrature), with a tolerance of 10°. The page shows which of them the station uses. A difference of 180° has no
  effect on the data and cannot be measured, thus the values are from −45° to 135°.
- **Data:** PI, PS, long PS, PTY, PTYN, TP, TA, M/S, DI, RadioText, RT+, AF, ECC, clock time, EON
  names, applications, group counts and raw groups.
- **RDS2:** level, phase and block errors of the subcarriers at 66.5, 71.25 and 76 kHz. This
  function was tested only with simulated signals that use the block structure of RDS.

The program finds that a TMC service is present, but it does not decode the messages.

## SCA

Injection, frequency offset and peak modulation of FM subcarriers from 41 to 92 kHz.

If the station also has RDS, the upper edge of the RDS signal increases the measured modulation of a
subcarrier at 67 kHz. With an RDS level of 4%, the error in the simulation is approximately 130 Hz.
Without RDS, the error is less than 1 Hz.

## Reflections and AM

ITU-R SM.1268-5, section 2.2, with mean values of 10 s:

- **AM depth:** below 5%, the location is always suitable.
- **Channel response:** level of the carrier for each instantaneous frequency.
- **Gradient:** if the channel response is more than half of the AM depth, the location is also
  suitable when the gradient is 0.4 %/kHz or less.

AM noise uses a de-emphasis of 75 µs. Synchronous AM is the same measurement without de-emphasis,
in a bandwidth of 15 kHz. The receiver and its filters have an effect on these values.

If the envelope of the signal shows only noise, the program gives a warning, because the
other results then have no meaning.
