# RDS data for encoders (UECP)

The screen *RDS* can send the received RDS data to RDS encoders and other programs. The format is UECP, the
Universal Encoder Communication Protocol (EBU SPB 490). For example, a relay transmitter can then send the
same station name, RadioText and traffic announcements as the received station.

**Do not connect the encoder of the received station itself.** It would get its own data.

## Connection

| Selection | Function |
|---|---|
| TCP: connect to an encoder | Desvio75 connects to the address, and tries again each 5 s after an interruption |
| TCP: other programs connect to Desvio75 | 10 programs or less can connect to the port. There is no password |
| UDP: send to an address | One datagram for each frame, without a confirmation |

Many encoders have only a serial port. Use a TCP to serial converter for them. The program ignores all
answers of the encoder.

## Messages

The program sends a change immediately, and all data after each repetition time and to each new connection.
Without a synchronized RDS signal, it sends nothing, thus the encoder keeps the last data.

| Data | Code (hex) |
|---|---|
| PI, PS, TA/TP | 01, 02, 03 |
| Decoder identification, music/speech, PTY | 04, 05, 07 |
| RadioText. A new text also changes the A/B flag | 0A |
| Clock, one time after each clock group of the station | 0D |
| Alternative frequencies (selection), if there are 25 or less | 13 |
| Name of the program type | 3E |
| All other groups (selection), one time each | 24 |

The other groups contain RadioText Plus, traffic data (TMC), other networks (EON) and open applications. An
encoder sends them only if its group sequence contains these group types.

## Limits

- The program puts all alternative frequencies into one list (method A), and replaces the list in the encoder.
  For a relay transmitter, this list is usually wrong, because its own frequency must be in it. Thus this
  selection is off as the standard.
- The program follows version 5.1 of the specification. RDS2 is not included.
- The tests compare the messages with the examples in the specification. No test with a real encoder was
  possible.
