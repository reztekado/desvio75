# Inspection and report

The screen *Report* measures a station during a fixed time and compares the results with the limits of
a standard. At the end, it makes a report as PDF and JSON.

## Meaning of the results

| Result | Meaning |
|---|---|
| Pass | The value is inside the limit also with the largest possible measurement error |
| Fail | The value is outside the limit also with the largest possible measurement error |
| Not sure | The limit is in the range of the uncertainty, or something disturbs the measurement |
| Not valid (only the total result) | The program lost samples, the converter had too much level, or the noise was too high. Correct the cause and measure again |
| Not measured | There is no result. The total result is then *Not sure* |
| Information | The standard has no limit, or the station does not send this signal |

The total result is *Pass* only if all checks are *Pass* or *Information*. The program uses these
uncertainties:

| Value | Uncertainty |
|---|---|
| Peak deviation | 2 kHz (ITU-R SM.1268). A sure result needs less than 73 kHz or more than 77 kHz |
| MPX power | 0.2 dB (ITU-R SM.1268) |
| Pilot, RDS and other subcarriers | 0.1 kHz |
| Carrier frequency | 1 ppm with a calibrated clock, 3 ppm without |
| Emissions and spectrum mask | 2 dB |
| RDS phase | 1° |

**Highest peak deviation** has two values. The first one ignores the highest 50 ms interval of each second, because a
disturbance of the reception can cause it. *Single peaks* include all intervals. *Peaks above 100%* counts these, thus
it can be more than zero if the first value is below 75 kHz.

**Many good stations have a peak deviation of exactly 75 kHz. Their result is always *Not sure*,** because no
receiver can measure this more accurately than the uncertainty in the standard.

These conditions also prevent a *Pass*:

- a C/N below 40 dB, or a location with reflections at some time of the inspection
- a channel filter below 300 kHz, a deviation bandwidth below 100 kHz, or a slow peak detector, because the
  peaks are then too low
- a sound card or an MPX file as the source, because the program cannot verify its level
- signals above 61 kHz that the program does not know. Switch on RDS2 or type the SCA frequency
- for the ITU mask, a C/N below 50 dB, which an RTL-SDR cannot reach

With noise, reflections or errors of the receiver, a high peak is also no *Fail*, because they make the peaks
higher.

## Procedure

1. Calibrate the clock of the dongle (*Calibration*). Without this, the uncertainty of the carrier
   frequency is 3 ppm, thus approximately 300 Hz. With it, the uncertainty is 1 ppm.
2. Tune to the station. Look at *Receiver*: the location must be suitable, and the converter must not
   be at its limit.
3. Open *Report*, select the limits and click *Start the inspection*. Use 15 minutes or more, because
   ITU-R SM.1268 needs this time.
4. Do not change the station or the settings of the receiver. This stops the inspection. You can use
   all other screens and listen to the audio.

The program starts all statistics again when the inspection starts. *End now* makes a report before
the end of the time. This is possible after one minute.

The reports are in the directory `desvio75-reports`, near the settings file. The program makes the PDF
from the JSON file when you open it.

## Limits: ANATEL

[Ato 8.104/2022](https://informacoes.anatel.gov.br/legislacao/atos-de-requisitos-tecnicos-de-gestao-do-espectro/2022/1687-ato-8104)
replaced Ato 4.174/2021 on 2022-08-01. The limits for the signal are the same. Ato 17.277/2023 changed
only items about fees.

| Check | Limit | Item |
|---|---|---|
| Carrier frequency | ± 2000 Hz | Anexo I, 1.1.2 |
| Highest peak, for stereo with a secondary channel | 110% (82.5 kHz) | Anexo I, 1.1.8 e) |
| Peaks above 100% | 15 per minute | Anexo I, 2.2 |
| Pilot | 8% to 10%, 19000 ± 2 Hz | Anexo I, 1.1.7 b) |
| Remaining 38 kHz subcarrier | 1% | Anexo I, 1.1.7 e) |
| RDS subcarrier | Locked to the pilot, phase ± 10° | Anexo III, 4.1 and 4.2 |
| All secondary subcarriers | 20% with stereo, 30% without stereo | Anexo I, 1.1.8 c) |
| Subcarriers above 75 kHz | 10% | Anexo I, 1.1.8 d) |
| Emissions from 120 to 240 kHz | −25 dB | Anexo I, 1.1.6 |
| Emissions from 240 to 600 kHz | −35 dB | Anexo I, 1.1.6 |
| AM noise | −50 dB | Anexo I, 1.1.5 b) |

Three interpretations of the program are important:

- The Ato does not define how to count peaks. The program counts the intervals of 50 ms that have a
  peak above 75 kHz, and uses the minute with the largest number.
- Item 2.2 does not permit frequent peaks above 100%, but item 1.1.8 e) permits peaks to 110% with a
  secondary channel. In this case, frequent peaks give *Not sure*, and not *Fail*.
- The receiver sees ± 1.05 MHz around its center. With a frequency offset of more than 450 kHz, one side of
  the station is not measured to 600 kHz. The check is then *Not sure*, and shows the measured range.
- The Ato does not define a bandwidth for the emissions. The program uses 1 kHz, as EN 302 018-2 does,
  and the highest mean value of one second.

The Ato has no limit for the MPX power. The report shows the value for information.

## Limits: ITU-R

| Check | Limit | Source |
|---|---|---|
| Carrier frequency | ± 2000 Hz | ITU-R SM.1045 |
| Highest peak | 75 kHz, uncertainty 2 kHz | ITU-R BS.450 |
| Samples above 77 kHz | 0.0001% | ITU-R SM.1268 |
| MPX power | The value in *Settings* (0 dBr in BS.412), uncertainty 0.2 dB | ITU-R BS.412 |
| Pilot | 8% to 10%, 19000 ± 2 Hz | ITU-R BS.450 |
| RDS | 1.0 to 7.5 kHz, locked, phase ± 10° | IEC 62106 |
| Spectrum mask | Margin 0 dB or more | ITU-R SM.1268 |

## Not in the report

The audio response, the distortion, the FM noise, the stereo separation and the crosstalk need test
signals, and not the normal program. Emissions at more than 600 kHz from the carrier are also not
included. The report is not an official document of an authority.
