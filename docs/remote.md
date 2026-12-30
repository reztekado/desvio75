# Access from other computers

You can operate the program on one computer (with the dongle and the antenna) and open its page on a
different computer, also over the internet.

## Switch on the access

1. Stop the program. On the computer with the dongle, type:

   ```bash
   ./desvio75 remote
   ```

   Type a password. The command makes a certificate and switches on the access.
2. Start the program: `./desvio75`. It shows the port (8074) and the SHA-256 value of the certificate.
3. Open the port in the firewall of the computer. On Fedora:

   ```bash
   sudo firewall-cmd --permanent --add-port=8074/tcp
   ```

   ```bash
   sudo firewall-cmd --reload
   ```

4. For access from the internet, forward the TCP port 8074 in your router to this computer.
5. On the other computer, open `https://<address>:8074/`. The address must start with `https`.

At the first visit, the browser shows a warning, because it does not know the certificate. Compare the SHA-256
value in the browser with the value in the terminal. If they are the same, continue. With a domain name, you
can use your own certificate: type the two PEM files in the screen *Remote*. After a renewal of the certificate,
start the program again.

`./desvio75 remote --port 443` uses a different port, `./desvio75 remote` changes the password, and
`./desvio75 remote --off` switches off the access.

## Password for looking only

A second password lets other persons see the measurements and listen, but not change something. Stop the program, and
type:

```bash
./desvio75 remote --view-password
```

The login page is the same: the password selects the rights. A person with this password can:

- see the measurements, graphs, alarms and reports, and download reports, logs and recordings
- listen in the browser, with an own volume
- select the screen, the theme and the unit. These selections stay in that browser

The person cannot change the station, a setting or the signals of the diagrams, and cannot start, stop, restart or update
the program. The program itself refuses these requests, not only the page. It also does not send the email addresses, the
network addresses and the directories to this person. If there is an error, this person sees only a general text.

`./desvio75 remote --no-view-password` removes the password, also if the access is off. `--off` does not remove it. After a new start of the program, all persons must log in
again.

## Protection

- The connection uses TLS 1.3. All data go through one port.
- After a wrong password, the address must wait before the next attempt: 30 s after the first one, 1 minute after the
  second one, then 2 minutes, 4 minutes and so on. The time doubles after each wrong password. The correct first
  password, a new start of the program, or one day without an attempt after the waiting time removes this. After the
  password for looking only, the wrong passwords before it still count.
- After *Log out*, the other pages of the same session also close, after 5 s or less.
- One address can have 50 connections or less. The program closes a connection that sends no request for 30 s.
- The settings file has the key of the certificate and a hash value of the password, but not the password. Do not
  give this file to other persons.
- A person with the first password can use all functions, and can also replace the program. The password can have
  any length, but a short one is easy to guess. Use a long password if the port is open to the internet, and use it
  nowhere else.
- The page on the same computer (port 8073) needs no password, but an update always needs it.
- A VPN or an SSH tunnel is safer than an open port, because attackers cannot see the program:

  ```bash
  ssh -L 8073:127.0.0.1:8073 user@computer
  ```

  Then open `http://127.0.0.1:8073/`. For the program, this is the same as a page on its own computer. Thus there is no
  audio in the browser, and *Listen* uses the speaker of the computer with the program.

## Audio in the browser

On the computer with the program, *Listen* uses the audio output of that computer (*Speaker*). On other computers, the
browser plays the audio. Select the format beside *Listen*:

| Selection | Function | Data rate |
|---|---|---|
| Opus 64, 128, 256 | This browser, with a small loss | 64, 128 or 256 kbit/s |
| FLAC | This browser, without loss: 48 kHz, 16 bits | Usually 0.6 to 1 Mbit/s |

This selection and the buffer are different for each browser. The audio needs a new version of Chrome, Edge, Firefox
or Safari. A format that the browser cannot play has the text *not in this browser*.

**Time of the readings:** each audio packet and each reading have the time of the signal. The page keeps the readings
until you hear the audio of the same time. The difference is less than 0.1 s with all buffers. When you change the
frequency, the page removes the old audio immediately. Bluetooth headphones can add a delay that the browser does
not know.

**Buffer:** the last line of the page shows the audio that waits in the browser. *Automatic* starts with 0.5 s and
uses two times the value after each interruption, up to 10 s. In the screen *Remote*, you can select a constant value.
The screen also shows the number of interruptions and the delay of the readings.

The clock of the dongle and the clock of your sound card are different. If the buffer goes too far from its target, the
page changes the speed by 0.2% for a short time. Before and after that, it plays the FLAC samples without a change.

## Data rate

The curves need much more data than the audio. *Monitor* needs approximately 7 Mbit/s with 10 curves in each second,
and 3.6 Mbit/s with 5, which is the standard value for other computers. *Overview* has no curves and needs 0.4 Mbit/s.
Change the number in the screen *Remote*. If the connection is too slow, the program first leaves out curves, thus
the audio continues.

## Update of the program

In the screen *Remote*, select the new program file (`desvio75` or `desvio75.exe`, not the archive), type the password and click
*Check and install*. The program does these steps:

1. It compares the type of the file: Linux or Windows, processor type and number of bits.
2. It starts the new version for a test. The test finds missing libraries, reads your settings and the certificate, and
   measures all test signals. The measurements of the old version continue at this time.
3. It gives the old file the name `desvio75-old`, and puts the new file in its place.
4. It stops, closes the dongle and starts the new version with the same options. The page opens again. On other
   computers, it asks for the password.

If a check finds an error, the page shows the reason and the old version continues. If the new version cannot start, for
example because its port is not free, the old version comes back automatically.

The program file keeps its present name. If you update a version with the name `mpx` in this way, the file is still `mpx`,
but it is Desvio75.

The program must have permission to write into its directory. It cannot know who made the file. Thus use only files from
a source that you trust. A version from before this function cannot be installed in this way, because you could not
update it again.
