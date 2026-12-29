# Band scan and search for harmonics

The screen *Scan* finds all stations of the band, compares them with an earlier scan, and looks for
harmonics of the active station. These functions interrupt the measurements, which then continue with
the same station.

## Band scan

1. **Survey.** The receiver moves through the band in steps of 1.6 MHz and measures the spectrum. A
   station must be on the raster of 100 kHz, and in its channel center it must be 8 dB or more above the
   noise and stronger than the frequencies beside it.
2. **Groups.** The receiver range of 2.4 MHz can contain several stations. The program selects positions
   with as many stations as possible, records each one, and measures all stations of the group at the same
   time. The stations are 200 kHz or more from the center, because a dongle has a DC error there.
3. **Check with a lower gain.** Two strong stations can make a third signal in the dongle. If the gain
   decreases by 6 dB, such a signal decreases more than the real stations. The table then shows *Made in
   the dongle*.

The standard range is 76.1 to 108 MHz. This includes the extended FM band of Brazil, below 87.5 MHz. You can select
a different range from 64 to 108 MHz. A full band needs 6 to 26 groups. With 5 s for each group, the scan takes one to
three minutes. A longer time finds more RDS names of weak stations.

If the gain in *Settings* is automatic, each position has its own best gain. The levels are the reading
minus the nominal gain. The real gain of a dongle can be 6 dB different, thus the levels of two stations
are only approximately comparable. With a level calibration, the table shows dBµV without this error.

The other values are a fast preview: the channel filter has only 200 kHz, because the adjacent stations
can be strong, and the time is short. For a correct measurement, tune to the station.

| Remark | Meaning |
|---|---|
| Made in the dongle | The signal is not a real station. Use less gain or a filter. |
| Same audio as … | A stronger station of the same group had the same audio at the same time. This can be a spurious emission, a mixing product, or a second transmitter without a delay. |
| Converter overload | The level was too high at this position. |
| Origin not checked | The signal is too weak for the check with a lower gain. |

*Other carriers* are narrow signals that are not a part of a station. Multiples of 14.4 MHz come from the
clock of the dongle.

## Changes

*Use this scan as the reference* stores the stations in the settings file. After each new scan, the list
shows new and missing stations, a different PI at the same frequency, and changes of the level of 10 dB or
more. This finds, for example, a transmitter without a license.

## Harmonics

The search measures the station and then its 2nd to 10th harmonic, to 1.1 GHz. The harmonic number n of an
FM signal also has n times the deviation. Thus the program demodulates each signal and measures the pilot:
if its deviation is n times that of the station (± 15%), the signal is really a harmonic, and not a
different transmitter, for example a television channel.

| Result | Meaning |
|---|---|
| No signal found | The level shows what the dongle can find. |
| Harmonic of the station | The pilot has the correct deviation. |
| Made in the dongle | The level decreases more than the gain. |
| Different transmitter, or too weak to identify | The pilot is different, or there is no pilot. |

**Limits of this method:**

- The dynamic range of a dongle is approximately 50 to 60 dB, and less for the wide high harmonics. The
  regulations need up to 80 dB. Thus the search can find a bad transmitter, but it cannot prove that a
  transmitter is good. For this, use a filter that removes the station itself.
- The antenna and the dongle have a different sensitivity at each frequency. Without a calibration, the
  levels can have an error of 10 dB or more.
