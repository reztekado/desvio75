// Plays the audio blocks. This code operates in the audio thread of the browser.

const RATE = 48000;
const TARGET = 0.25 * RATE; // Frames that wait in the buffer.
const SIZE = 2 * RATE;

class Player extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buffer = [new Float32Array(SIZE), new Float32Array(SIZE)];
    this.written = 0;
    this.position = 0;
    this.playing = false;
    this.port.onmessage = ({ data }) => this.add(data);
  }

  add(samples) {
    for (let n = 0; n < samples.length; n += 2) {
      const index = this.written % SIZE;
      this.buffer[0][index] = samples[n];
      this.buffer[1][index] = samples[n + 1];
      this.written++;
    }
    // After an interruption, continue with the newest audio.
    if (this.written - this.position > 3 * TARGET) this.position = this.written - TARGET;
  }

  process(_, [output]) {
    const waiting = this.written - this.position;
    if (!this.playing && waiting >= TARGET) this.playing = true;
    if (this.playing && waiting < output[0].length + 2) this.playing = false;
    if (!this.playing) return true;
    // The clocks of the receiver and of the sound card are different. A small change of the
    // speed keeps the buffer at its target.
    const speed = 1 + 0.002 * Math.max(-1, Math.min(1, (waiting - TARGET) / TARGET));
    for (let n = 0; n < output[0].length; n++) {
      const first = Math.floor(this.position);
      const part = this.position - first;
      output.forEach((channel, c) => {
        const source = this.buffer[Math.min(c, 1)];
        channel[n] = source[first % SIZE] * (1 - part) + source[(first + 1) % SIZE] * part;
      });
      this.position += speed;
    }
    return true;
  }
}

registerProcessor("player", Player);
