# Permanent monitoring: log and alarms

The screens *Logger* and *Alarms* let the program operate without a user. If the receiver stops because
of an error, the program tries to start it again each 10 s. After a start of the program,
press *▶ Start* on the page. The log and the alarms then continue with the same settings.

## Log

The program writes one line for each interval into a CSV file in the directory `desvio75-logs`, near the
settings file. There is one file for each day, with the local date. The program deletes files that are
older than the selected number of days.

With *Change between the stations of the list*, the receiver goes from one station to the next one, with
50 stations or less. The interval is then the time at each station. The first 2 s at each station are not
in the log, because the measurements must settle. The manual selection of a different station has an
effect only until the next change. An inspection (*Report*) stops the changes until its end. After the end of the
changes, the receiver goes back to the station that was active before them.

| Column | Contents |
|---|---|
| `time` | End of the interval, local time with the difference from UTC |
| `station`, `pi`, `ps` | Name from the list or from RDS, and RDS data |
| `seconds` | Time that the line includes |
| `level_dbfs`, `gain_db`, `level_dbuv` | Converter level, gain, and input level with a calibration |
| `carrier_to_noise_min_db` | Lowest C/N |
| `peak_max_khz`, `peak_mean_khz` | Highest and mean value of the peaks of each second |
| `overshoots_75_khz` | Intervals of 50 ms with a peak above 75 kHz |
| `percent_above_77_khz` | Part of the samples, as in ITU-R SM.1268 |
| `mpx_power_60s_max_dbr` | Highest power of 60 s. Empty if the interval is shorter |
| `mpx_power_mean_dbr` | Mean power of the interval |
| `left_db`, `right_db` | Mean RMS level with de-emphasis, relative to 75 kHz |

Without a carrier, only the level and the C/N have a value.

## Alarms

An alarm starts when its condition is present for the selected time, and ends when the condition is
absent for the same time, but for 10 s or more. With a change between stations, each station has its own
alarms. If the receiver goes to a different station that is not in the list, the alarms of the last station end. If the
time of a rule is longer than 80% of the time at a station, the program uses these 80%.

During the alarm *No signal*, the program does not check the other rules of the station.

All events are in the file `desvio75-logs/alarms.csv`.

Two alarms are off until you switch them on, because their values depend on your antenna and on the station:

- **Reflections (multipath):** the location is not suitable as in ITU-R SM.1268, and the AM depth is above the limit.
  Look at the usual value of your location in the screen *Receiver*, and select a higher limit.
- **Pilot AM is high:** see [Measurements](measurements.md). Look at the usual value of the station in the screen
  *Overview*, and select a higher limit.

With a C/N below 35 dB, the program does not check these two alarms, because noise has the same effect.

### Email

The program collects alarms for 5 s, and sends one email in a minute or less. After an error, it tries
again each minute with the same events. The program checks the certificate of the server with the
certificates of the operating system.

The settings file contains the password without encryption, because the program needs it. Use a password
that is only for this program, if your provider permits this. The web page never gets the password, and a
change of the server or the user deletes it.

### Syslog

One UDP message for each event, as in RFC 5424: facility `local0`, severity `warning` at the start and
`notice` at the end of an alarm.

### SNMP

One trap of version 2c for each event. The program has no registered number, thus it uses the part of the
Net-SNMP tree for private tests. The program does not answer SNMP requests.

| Object identifier | Contents |
|---|---|
| `1.3.6.1.4.1.8072.9999.9999.75.0.1` | Trap: start of an alarm |
| `1.3.6.1.4.1.8072.9999.9999.75.0.2` | Trap: end of an alarm |
| `1.3.6.1.4.1.8072.9999.9999.75.1.1.0` | Number of the alarm |
| `1.3.6.1.4.1.8072.9999.9999.75.1.2.0` | Frequency in kHz |
| `1.3.6.1.4.1.8072.9999.9999.75.1.3.0` | Name of the station |
| `1.3.6.1.4.1.8072.9999.9999.75.1.4.0` | Text |

Numbers of the alarms: 1 receiver, 2 no signal, 3 input level, 4 peak deviation, 5 MPX power, 6 pilot,
7 RDS, 8 wrong station, 9 silence, 10 one audio channel, 11 reflections, 12 pilot AM.

SNMP 2c and syslog have no encryption. Use them only in your own network or through a VPN.
