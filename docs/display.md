# Web page

```bash
./desvio75
```

The program shows an address, usually `http://127.0.0.1:8073/`. It does not open a browser. Open the
address yourself. The measurements operate in the program, and the web page only shows the results. You can
close and open the page at any time.

After the start of the program, the measurements are stopped. Press *▶ Start* on the page. A change of the frequency
or of the settings of the measurement also starts them.

Press Q in the terminal to stop the program. Ctrl+C also stops it.

Without a different setting, only this computer has access to the display: the web server uses the address
127.0.0.1 and rejects requests from web pages of the internet. For access from other computers, audio in the
browser and updates, see [remote.md](remote.md).

| Option | Function |
|---|---|
| `--settings FILE` | Uses a different settings file |
| `--port 8080` | Uses a different port |

## Settings file

All settings, calibrations, stored frequencies and selections for the graphs are in the file
`desvio75-settings.json` in the directory of the program. The screen *Settings* shows its location. If the
program cannot write the file, a message appears.
The program had the name *mpx* before. If there is only a file `mpx-settings.json` in the directory, the program copies
its settings and calibrations. If there is no file, it copies the settings of the first versions from the directory of the user
(`~/.config/mpx` or `%APPDATA%\mpx`). It does not change the old files. You can delete them.

## Tuning

Type the frequency and press Enter. The decimal point is optional: `1045` is 104.5 MHz. With the arrow
keys, you change the frequency by 0.1 MHz, and with Page Up and Page Down by 1 MHz. The star stores a
frequency.

The status bar below the screen shows the source, the time of the measurement and the condition of the receiver. *CPU*
at its right end is the usage of the program on its computer, as the mean value of the last 3 s. 100% is one CPU core,
thus the value can be higher than 100%. It does not include the browser.

## Screens

| Screen | Contents |
|---|---|
| Monitor | All important data on one page without scrolling: station, levels, loudness, three spectra and two oscilloscopes |
| Overview | The most important values with their limits. **Expert view** shows all values |
| Spectrum | RF spectrum, its changes over time, and the spectrum of the MPX or audio signals |
| Scope | Oscilloscope with trigger, for the MPX, audio and RDS signals |
| Mask | Spectrum mask of ITU-R SM.1268-5, Annex 1 |
| Statistics | Deviation statistics of ITU-R SM.1268-5, Annex 2, and graphs of up to 24 hours |
| RDS | All RDS data, group types and raw groups |
| Audio | Loudness (EBU R 128), PSR, punch, levels, correlation and stereo image |
| Receiver | Load of the converter, quality of the measurement location, and processor |
| Dongle | Tests of the dongle, its USB connection and its signal |
| Calibration | Clock error (ppm) and input level in dBµV. See [calibration.md](calibration.md) |
| Remote | Audio in the browser, access from other computers, and update of the program. See [remote.md](remote.md) |
| Settings | Source, receiver, measurement, audio output, sound card and file, with an explanation of each setting |

In the spectrum, scope and mask diagrams, a click sets a marker. Two markers show the difference. A
double click removes them.

## Unit for the deviation

Beside *Theme*, select **kHz** or **%**. 100% is a deviation of 75 kHz. The selection changes all measured
deviations, their limits and their graphs. The entries in *Settings*, the value *0 dB =* and the modulation of
the SCA subcarriers stay in kHz.

## Screen Monitor

- **Top:** carrier to noise ratio, input level (only after a calibration) and converter peak, the frequency
  and the RDS data. Lit flags are on: TP, TA, MS (music), ST (stereo), AH (artificial head) and CMP
  (compressed). The percentage shows the RDS blocks with errors.
- **Color of the frequency:** this shows the quality of the reception from the C/N.
  - Green, 40 dB or more: the noise adds less than 2 kHz to the peak deviation.
  - Yellow, 20 to 40 dB: pilot, RDS and MPX power are correct, but the peak deviation is too high (up to
    11 kHz at 25 dB, and up to 19 kHz at 20 dB). A lower value of *Measure deviation up to* decreases this error.
  - Red, below 20 dB: do not use the measurements. Only the pilot level stays correct.
  - No color: the program cannot measure the C/N, for example with a sound card.

  The color does not include reflections of the signal and signals from other stations. The bar *C/N* has the same
  colors.
- **Bar dBµV:** the input level, which needs a calibration. The colors compare the field strength with the minimum
  values for stereo in [ITU-R BS.412-9](https://www.itu.int/rec/R-REC-BS.412/en), Table 1. Dark blue is too low, light
  blue is sufficient in rural areas (54 dBµV/m), green in urban areas (66 dBµV/m), and bright green in large cities
  (74 dBµV/m). The program calculates the field strength from the input level, the frequency and the gain of your
  antenna. Type the gain in the screen *Condition* and the loss of the cable in *Settings*. The standard uses the
  median at a height of 10 m, thus the color does not prove the coverage of a station. With an indoor antenna, it is
  only a rough guide.
- **Bar I/Q:** the highest peak at the converter of the receiver. Blue is too low, and green is the best range from
  −12 dBFS. Yellow is less than 3 dB to the overload, and red is the overload. The scale has more space near 0 dBFS.
- **Numbers:** green is surely in the limits, and yellow is near or outside the limits. See
  *Colors of the results* below.
- **Deviation:** the measurement uncertainty in ITU-R SM.1268 is 2 kHz. Thus the deviation and the lamp
  *> 75 kHz* are yellow from 73 to 77 kHz: it is not sure that the station has too much deviation. They
  are red only above 77 kHz with good reception. If *Measure deviation up to* is below 100 kHz, its value is below the numbers.
- **De-mod:** peaks of L and R in the last second, without de-emphasis.
- **Level bars:** L and R after the de-emphasis. 0 dB is 75 kHz deviation. The colors are green up to −12 dB,
  yellow from −12 to −8 dB, and red above. They are only a help to read the level, and not a limit of a
  standard. The scale is linear from −24 to +3 dB. Below, to −60 dB, it is compressed. The bar is the RMS
  level of the last 600 ms, which moves almost as a VU meter. The line is the peak. It rises immediately and
  falls by 20 dB in 1.7 s, as in IEC 60268-18. The page moves the bar and the line smoothly between two
  results, thus they are 0.1 s later. The standard VU meter (IEC 60268-17) has a rise time of 300 ms and shows
  the mean value, not the RMS value.
- **Short-term loudness:** the last 10 minutes, with the time of your computer.
- **RF spectrum:** the full range of the receiver. Each field of the grid is one FM channel of 200 kHz, and
  the active station is in the center of its field. Click on a station to tune to it. The bright part is
  the active station.
- **Spectrum:** select the signal in the title. The MPX spectrum shows 0 to 63 kHz. The screen *Spectrum*
  shows more. The two screens use the same signal.
- **RF spectrum over time** (screen *Spectrum*): the newest line is at the top. The colors go from blue for the
  noise through green and yellow to red and white for the highest level. The range changes slowly with the signal,
  thus a color is not a fixed level.
- **Audio:** mean energy of the last 10 seconds, after the de-emphasis. Each value is the power in a band
  of 1/12 octave, and 0 dB is a sine wave with 75 kHz deviation. The curve has an additional slope as in
  other audio analyzers: a spectrum with −4.5 dB per octave is a horizontal line, and the level at 1 kHz
  does not change. The channels are the same as those for listening (see below), but you can select them
  independently. The program measures this curve before the audio low-pass filter. It stops near 15 kHz.
- **Oscilloscope:** the same signal and the same *Time* as the screen *Scope*. If you change them on one
  screen, they also change on the other one.
- **Oscilloscope 2:** a second signal with the same *Time*. The default is *Quadrature*, the 38 kHz signal with a
  phase error of 90°. If the phase of the station is correct, this is a horizontal line.
- **⛶** shows only this screen on the full display. Esc closes it.

## Screen Dongle

This screen shows if the dongle, its USB connection and the computer operate correctly. *Results* has one
line for each check, and tells what you can do. The program measures these values only while the screen is
open. Two tests interrupt the measurements:

- **Test the connection:** the dongle sends a counter instead of the signal for 10 seconds. Thus the
  program finds lost samples. It cannot find a loss of exactly 256 bytes, or a multiple of it. This also
  shows as a delay in the diagram, or as an error of the sample clock.
- **Test all gains:** the program measures the station and the noise with each gain. *Best gain* is the
  lowest gain with a distance between them that is not more than 0.5 dB below the best one. The converter
  peak must be below -3 dBFS. *Use this gain* selects it, and *Automatic* in *Settings* removes the selection.

Other values:

- **Delay:** additional time between two USB blocks. The normal time is 13.7 ms.
- **Sample clock:** the program compares the sample rate with the clock of the computer. The value needs 10 s
  and becomes more accurate with time. The ± value includes only the irregular arrival times, and not the
  error of the computer clock. On Windows, that error can be some ppm or more.
- **I/Q diagram:** a station is a ring around the center. An ellipse shows an error between I and Q. A flat
  edge shows a converter level that is too high.
- **I/Q balance:** the program calculates the level of the images from the samples. An RTL-SDR makes I and Q
  digitally, thus the errors must be very small.
- **DC level:** the error at the center of the receiver. It is not in the channel with a frequency offset
  above 200 kHz.
- **Lowest noise:** the noise in the quiet parts of the receiver range, calculated for 200 kHz. If there are
  stations on all channels, the real value is lower.
- **Occupied bandwidth:** the range with 99% of the power (ITU-R SM.328). It changes with the program of the
  station, and is usually less than 200 kHz.

## Frequency offset

The dongle is tuned below the station by the frequency offset, and the program moves the station to the
center digitally. With an offset of +600 kHz and a station at 104.5 MHz, the dongle is tuned to
103.9 MHz. The default is +300 kHz.

- The offset can be from -850 to +850 kHz with the standard channel filter of 300 kHz.
- With values from -200 to +200 kHz, the center of the receiver is in the channel. Its DC error can
  then disturb the measurement.
- The filter in the receiver chip is not flat at a large offset (0.4 dB between 450 and 750 kHz). The
  program corrects this.
- With more than 450 kHz, the receiver range ends before +600 kHz from the station. The emission check of
  the ANATEL report is then not complete, and shows *Not sure*. All other measurements are the same.

**Which value is the best?** The software has the same accuracy with all values, but the dongle and the
signals around your station can make a difference:

- The tuner also receives its mirror frequency with a lower level. It is 3.63 MHz minus two times the offset
  above the station: 3.03 MHz at +300 kHz, 2.43 MHz at +600 kHz and 4.23 MHz at -300 kHz. A strong station
  there disturbs the measurement.
- The dongle makes noise and weak carriers itself. They are not the same at all frequencies.

*Find the best frequency offset* in the screen *Dongle* measures the station two times at ±300, ±450, ±600
and ±750 kHz and at your present offset. It selects by the C/N and the AM noise, and does not use offsets
with too much level. Differences below 1 dB (C/N) and 2 dB (AM noise) are not important. If more than one
offset is good, the best one is that with the smallest distance, because it also permits the full emission
check. The result is valid for this station, this place and this dongle.

## Files as source

Select the source *File* in *Settings*, and type the path of the file:

- `.wav`: MPX signal with a sample rate of 192 kHz or similar
- `.cu8` or a different name: receiver samples (I/Q) with 2.4 MS/s, unsigned 8-bit
- `.cs8`: the same, but signed

The program plays the file at normal speed. At the end, the last results stay on the page. *Copy all
results* in the screen *Receiver* gives all values as JSON text.

## Audio output

The program plays the audio itself, through PipeWire on Linux and WASAPI on Windows. The sound does
not go through the browser. Select the output in *Settings*. The output uses the current sample rate of the
system, for example 44.1, 48 or 192 kHz, and the program changes the rate of the audio.

The controls beside *Listen* change only the sound. They have no effect on the measurements.

| Channels | Left and right loudspeaker |
|---|---|
| L \| R | Stereo |
| R \| L | Stereo with exchanged sides |
| M \| M | Sum signal, (L+R)/2 |
| S \| S | Difference signal, (L−R)/2 |
| T \| T | Test of the 38 kHz phase: the S signal with a phase error of 90° |
| L \| L, R \| R | One channel on the two sides |

With T, there is almost no sound if the station has the correct phase between the pilot and the 38 kHz
signal. You hear the S signal if the phase is wrong. The idea comes from the program
[sdr-j-fm](https://github.com/JvanKatwijk/sdr-j-fm). *Overview* shows the same error in degrees.

The **low-pass filter** can be 15, 16, 17, 17.5, 18 or 20 kHz, or off. *Off* gives all signals up to
22 kHz (20 kHz with an output of 44.1 kHz). Up to 17.5 kHz, the pilot is fully removed. At 18 kHz it is
weaker, and with 20 kHz or *Off*, the pilot stays in the audio. Above 16 kHz, the S signal also contains
a part of the RDS signal.

**0 dB =** sets the deviation for an audio peak of 0 dBFS at the highest volume. The default is 75 kHz. If a
station has too much deviation, use a higher value, for example 100 kHz. The lamp *Audio clipping* shows
that the peaks are too high for the output. In the screen *Audio*, one button sets the value to the
highest deviation of the station. Only the audio output has this limit: the FM decoder and the
measurements have no limit at 75 kHz.

The input for an MPX signal is different: on Linux, the program reads the sound card hardware directly.
PipeWire usually converts its inputs to 48 kHz, which removes the stereo and RDS parts of the signal.
No other program can use this input during the measurement.

## Notes

- **Mask:** the standard needs three measurements of 5 minutes and a signal that is 50 dB above the
  noise. The 8-bit converter of an RTL-SDR usually cannot give 50 dB. The result is then only an
  indication. The detector *Swept* simulates the analyzer of the standard. *Real-time* sees all short
  peaks and is stricter. A slow test tone with exactly 75 kHz deviation is 0.5 dB above the mask, which
  starts at 74 kHz.
- **C/N:** this is an estimate from the noise in the RDS band. In the simulation, its error is less
  than 1.5 dB.
- **Loudness:** the program measures as EBU R 128 and ITU-R BS.1770 specify. LUFS-M (momentary) is the mean value of
  0.4 s and LUFS-S (short-term) of 3 s. The standard has no gate for these two values. LUFS-I (integrated) is the
  mean value since the last reset, with the two gates of the standard: parts below −70 LUFS, and parts more than
  10 LU below the mean value, have no effect. LUFS-L (long-term) is the same for the last 10 s. It is not a part of
  EBU R 128, and comes from the program LSP Referencer. LUFS-I passes the cases 3, 4 and 5 of EBU Tech 3341. With an
  irregular signal of 90 s, the values agree with those of [libebur128](https://github.com/jiixyj/libebur128): the
  largest difference is 0.02 LU.
  0 LUFS refers to a 1 kHz sine wave with 75 kHz deviation in both channels after the de-emphasis. This is not the
  loudness in the studio, thus the target of −23 LUFS in EBU R 128 is not a limit for these values.
- **Levels in the screen *Audio*:** the deviation that the left and the right channel cause, before the de-emphasis.
  The bar is the highest peak of the last second, and the RMS level is for the same second. These are not the levels
  of the audio that a listener hears. The bars of *De-mod* in the screen *Monitor* show those, after the
  de-emphasis.
- **PSR:** the peak to short-term loudness ratio of AES Convention e-Brief 373. This is the sample peak of
  the two channels, with an instant rise and a decay of 0.5 dB/s, minus the short-term loudness (3 s).
  Negative values are 0. The program measures it after the de-emphasis.
  The number is green from 8.0 dB and yellow below it.
- **Punch (experimental):** how strong a listener feels the beats of the music. The method is that of S. Fenton and
  H. Lee, University of Huddersfield: [*A Perceptual Model of "Punch" Based on Weighted Transient
  Loudness*](https://doi.org/10.17743/jaes.2019.0017) (2019). The program uses the real-time version of
  A. Parker, S. Fenton and H. Lee (2018), and parameters of their
  [Perceptual Punch Tool](https://zenodo.org/records/4560084). It keeps only the quick changes of the audio, and
  finds the start of each sound in five octave bands from 63 Hz to 1 kHz. A sound starts when the energy of 0.1 s
  is more than the mean of the last three energies plus the median of the last five. Low bands and fast starts
  have a larger weight. This gives 20 scores in each second. A score without the start of a sound is −100 dB.
  - **P95:** the highest 5% of the scores of the last 7 s are above this value. A higher value is more punch. In
    the listening tests of the authors, this value agreed best with the listeners.
  - **P95M:** P95 in percent of the mean value. A lower value is more punch: the strong beats are then clearer than
    the other sounds. The program of the authors shows the same number with a minus sign.
  - **Mean:** the mean value of the scores. The authors did not compare this value alone with listeners. It shows
    mostly how many scores contain the start of a sound.

  The program calculates the scores for a loudness of −23 LUFS, as in the listening tests. It uses LUFS-L for this,
  because each piece of music in these tests had only 7 s. The first values come after 10 s, and a louder or quieter
  program has no effect after the same time. The audio after the de-emphasis ends at 15 kHz. For
  one test signal, P95, P95M and the mean are within 0.02 of those of the original program, if the level is the
  same. Use the values to compare stations or settings of a processor in this program.
- **Speech meter (screen *Monitor*, experimental):** it is off until you switch it on in *Settings*. The two boxes are then
  dark. The program needs the folder `speech`, which is in the zip file. Keep it beside the program file. If you replace
  only the program file, for example in the screen *Remote*, copy this folder one time. The meter needs approximately 15%
  of one processor core.
  - **Speech (LUFS):** the loudness of the parts with speech in the last 10 s. Compare it with LUFS-S during the music.
  - **Speech clarity:** how clear the speech is above music, noise and distortion. A trained network finds the speech
    sounds, and the program measures how clearly they change ([method LEAP](https://www.isca-archive.org/interspeech_2017/huber17_interspeech.html)).
    In a test with 64 mixes in Portuguese and English, the mean value was 82% with a voice 20 dB above the background,
    54% with 4 dB and 21% with −5 dB. The scale is that of this program, and not that of other meters.
  - The numbers come after 2 s of speech, and disappear some seconds after its end. The network uses the sound of the
    language only, thus it does not show if a listener knows the words.
  - Each voice has its own usual value, with differences of 10% to 20%. Use the meter to compare the same voice with
    different settings or background music. Rap and some songs count as speech.
- **Graphs of 6 and 24 hours (screen *Statistics*):** the program stores the lowest and the highest value of each
  minute. A short error thus stays visible. A gap is a time without a signal or a measurement. Each station has its own
  graphs, also with a change between the stations. A change of the settings, a stop and the button *Reset* do not
  delete these graphs, but the end of the program does. For permanent values, use the
  [log](monitoring.md).
- **MPX power:** the limit of 0 dBr is a part of ITU-R BS.412. Not all countries use it. You can change
  the limit in *Settings*. This has no effect on the measured value.

## Oscilloscope display

The button *Display options* (screen *Scope*) or the gear (screen *Monitor*) opens a window with the options
of the oscilloscopes. Each change has an effect immediately.

| Option | Values |
|---|---|
| Style | *Phosphor* shows all sweeps. *Lines* shows one sweep in each picture |
| Persistence | 0.05 to 10 s, or infinite. After this time, the brightness is 37%. No effect on *Lines* in the screen *Scope* |
| Colors | Color of the theme, green, amber, cyan, blue, white, red, or a color scale |
| Brightness | × 0.25 to × 6 |
| Glow | Light around the beam, or off |
| Points | 320 × 112, 640 × 224 or 960 × 336 |

The style is for each browser. The standard is *Phosphor* on the computer with the program and *Lines* for
remote access, because *Phosphor* needs 0.4 to 3.2 MB/s for each oscilloscope. The other options are the
same in all browsers.

*Phosphor* simulates the screen of an analog oscilloscope:

- The program draws all samples, also between two pictures. Thus one single short peak is visible.
- The energy of a point is the time that the beam stays there. Fast parts of the signal are dark.
- The energy decreases exponentially with the time, independent of the number of pictures.
- The glow decreases almost exponentially with the distance from the beam.
- With a short *Time*, the program calculates the points between the samples.

With infinite persistence, the display keeps all peaks until you click *Clear*. The article
[Algorithm for simulating Phosphor Persistence of Analog Oscilloscopes](https://richardandersson.net/?p=350)
by Richard Andersson describes the same physical model.

## Colors of the results

Green shows that a value is surely inside its limits, and red that it is surely outside. Yellow is for a value
near a limit, or outside the limits without a sure measurement. Without a color, there is no sure result.
For example, the peak deviation is green up to 73 kHz, yellow from 73 to 77 kHz, and red above this. Green
also needs a C/N of 40 dB or more, a location without important reflections (after 10 s), no overload, and
settings with the full accuracy. For a source without a receiver, there is no green peak deviation, because the
program cannot verify its level.
