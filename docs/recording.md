# Recordings and condition of the signal

## Recorder

All recordings are in the directory `desvio75-recordings`, near the settings file. Each name has the local
date and time and the frequency.

| Recording | Format | Size |
|---|---|---|
| Audio | Opus with 64, 128 or 256 kbit/s, or FLAC with 16 bits, 48 kHz | 29 to 450 MB in one hour |
| MPX signal | WAV, 300 kHz, 16 bits. The full range is 150 kHz deviation | 36 MB in one minute |
| Receiver samples | `.cu8`: I and Q with 8 bits, 2.4 MS/s | 288 MB in one minute |

**Audio.** This recording is permanent. After a start of the program, it continues when you press *▶ Start* on
the page. It always has left and right, to 15 kHz, with the de-emphasis. The files start at full times, for example at each hour. A new
station or new settings also start a new file. The program deletes audio files that are older than the
selected number of days.

There is no audio recording during the change between stations (*Logger*), and none from a file.

**MPX signal and receiver samples.** You start these recordings, and they end after the selected time or
with a change of the station. The program never deletes them. *Measure* uses a file as the signal source,
and *Back to the receiver* ends this. The MPX signal has no carrier offset, thus only a recording of the
receiver samples keeps the frequency error, the reflections and the adjacent stations.

If the drive is too slow or full, the recording ends and the page shows an error. The permanent audio recording
makes a new attempt at the start of the next file. A recording never has hidden gaps. Drives with the format FAT32 permit only 4 GB in one file, which is 15 minutes of receiver
samples.

## Condition of the signal

The screen *Condition* shows problems with their probable causes. The program uses fixed rules, and shows
a problem only if it was present for more than 5 of the last 10 seconds. Some examples:

| Measurement | Probable cause |
|---|---|
| Peaks too high, pilot also too high | Input level of the exciter |
| Peaks too high, pilot normal, MPX power high | Output level or density of the audio processor |
| Peaks too high, pilot and MPX power normal | Limiter, or overshoots after the processor |
| Negative correlation of left and right | Wrong polarity of one channel |
| RDS errors with good reception | Composite clipping, or RDS level |
| RDS errors with reflections | Reception |

The rules are in `crates/mpx-meter/src/condition.rs`.

## Comparison

The program makes mean values of 5 s. *Store the values of now* keeps them with a name, for example for one
antenna. The table then shows the present values, the stored values and the difference. You can store 20
readings. *Level minus gain* is comparable also without a level calibration, but the nominal gains of a
dongle have errors: [measurements of an RTL-SDR Blog V3](https://blog.febo.com/?p=267) show up to 6 dB. Thus
use the same gain for both readings, or make a level calibration.

## Transmitter power (ERP)

This needs a level calibration. The program calculates the field strength from the input level:

    E (dBµV/m) = U (dBµV) + 20 log f (MHz) − G (dBi) − 29.78

and then the ERP for free space, relative to a half-wave dipole:

    ERP (dBkW) = E − 106.92 + 20 log d (km) + additional path loss

The path is usually not free space, thus the result is only an estimate and can be wrong by a factor of 10
or more. If you know the correct ERP, type it: the program then calculates the additional path loss, and
the estimate shows later changes of the power.
