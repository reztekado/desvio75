// Audio thread of the browser: keeps the audio in a buffer and plays it.

/** Frames in the memory: 21 s. */
const SIZE = 2 ** 20;
const MASK = SIZE - 1;
/** The clocks of the receiver and of the loudspeaker are different. This change of the speed cannot
 * be heard. */
const CORRECTION = 0.002;
/** Interpolation filter for the correction. */
const TAPS = 32;
const PHASES = 256;
const FILTER = Array.from({ length: PHASES + 1 }, (_, phase) =>
  Float32Array.from({ length: TAPS }, (_, n) => {
    const x = n - (TAPS / 2 - 1) - phase / PHASES;
    const window = Math.cos((Math.PI * x) / TAPS) ** 2;
    return (x === 0 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x)) * window;
  }));

class BufferedPlayer extends AudioWorkletProcessor {
  constructor() {
    super();
    this.data = [new Float32Array(SIZE), new Float32Array(SIZE)];
    this.target = 0.5 * sampleRate;
    this.interruptions = 0;
    this.lastStatus = 0;
    this.clear();
    this.port.onmessage = ({ data }) => {
      if (data.clear) this.clear();
      if (data.target) this.target = data.target * sampleRate;
      if (data.channels) this.add(data);
    };
  }

  clear() {
    this.end = 0; // Number of frames that came.
    this.position = 0; // Number of frames that were played. It can have a fraction.
    this.times = []; // Signal times of some frames.
    this.isPlaying = false;
    this.direction = 0; // Of the active correction.
  }

  add({ channels, time }) {
    const length = channels[0].length;
    channels.forEach((samples, c) => {
      const start = this.end & MASK;
      const first = Math.min(length, SIZE - start);
      this.data[c].set(samples.subarray(0, first), start);
      this.data[c].set(samples.subarray(first), 0);
    });
    this.times.push({ frame: this.end, time });
    this.end += length;
  }

  get waiting() {
    return this.end - this.position;
  }

  /** Signal time at the position. */
  get time() {
    while (this.times.length > 1 && this.times[1].frame <= this.position) this.times.shift();
    const [last] = this.times;
    return last ? last.time + (this.position - last.frame) / sampleRate : null;
  }

  /** Speed that brings the buffer back to its target. Usually, there is no change of the audio. */
  speed() {
    const error = this.waiting - this.target;
    const limit = Math.max(0.3 * this.target, 0.1 * sampleRate);
    if (Math.abs(error) > limit) this.direction = Math.sign(error);
    else if (error * this.direction <= 0) this.direction = 0;
    return 1 + this.direction * CORRECTION;
  }

  process(_, [output]) {
    const length = output[0].length;
    if (this.waiting > 2 * this.target + sampleRate) {
      // After an interruption, much audio can come at once. Continue near the target.
      this.position = Math.floor(this.end - this.target);
    }
    if (!this.isPlaying && this.waiting >= this.target) this.isPlaying = true;
    if (this.isPlaying && this.waiting < length + TAPS) {
      this.isPlaying = false;
      this.interruptions += 1;
    }
    this.sendStatus();
    if (this.isPlaying) this.play(output, length);
    return true;
  }

  play(output, length) {
    const speed = this.speed();
    // Without a correction, the samples do not change.
    if (speed === 1) this.position = Math.round(this.position);
    for (let n = 0; n < length; n++) {
      const frame = Math.floor(this.position);
      const phase = Math.round((this.position - frame) * PHASES);
      this.data.forEach((data, c) => {
        if (!output[c]) return;
        let sum = 0;
        if (phase === 0) sum = data[frame & MASK];
        else for (let k = 0; k < TAPS; k++) sum += FILTER[phase][k] * data[(frame + k - TAPS / 2 + 1) & MASK];
        output[c][n] = sum;
      });
      this.position += speed;
    }
  }

  sendStatus() {
    if (currentTime - this.lastStatus < 0.05) return;
    this.lastStatus = currentTime;
    this.port.postMessage({
      at: currentTime, time: this.time, isPlaying: this.isPlaying,
      waiting: this.waiting / sampleRate, interruptions: this.interruptions,
    });
  }
}

registerProcessor("buffered-player", BufferedPlayer);
