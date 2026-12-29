# Inspection and report

The screen *Report* measures a station during a fixed time and compares the results with the limits of
a standard. At the end, it makes a report as PDF and JSON.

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

## Results

| Result | Meaning |
|---|---|
| Pass | All values are in the limits. |
| Fail | One or more values are out of the limits, and the measurement uncertainty cannot be the cause. |
| Not sure | A value is out of the limits, but the uncertainty or a different station can be the cause. A time below 15 minutes and unsuitable reception also give this result. |
| Not valid | The program lost samples, the converter had too much level, or the noise was too high. Correct the cause and measure again. |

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
