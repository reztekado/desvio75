// Plays the audio of the program in this browser, and shows the readings at the correct time.

const RATE = 48000;
/** First part of a FLAC file: 48 kHz, two channels, 16 bits and 1920 samples in each frame. */
const FLAC_HEADER = Uint8Array.from([
  0x66, 0x4c, 0x61, 0x43, 0x80, 0, 0, 34, 0x07, 0x80, 0x07, 0x80, 0, 0, 0, 0, 0, 0,
  0x0b, 0xb8, 0x02, 0xf0, ...Array(20).fill(0),
]);
/** Shortest and longest buffer of the automatic selection in seconds. */
const [MIN_BUFFER, MAX_BUFFER] = [0.5, 10];

const configuration = (format) => ({
  codec: format === "flac" ? "flac" : "opus",
  sampleRate: RATE,
  numberOfChannels: 2,
  ...(format === "flac" && { description: FLAC_HEADER }),
});

/** Tells if this browser can play a format. */
export async function canPlay(format) {
  if (!globalThis.AudioDecoder || !globalThis.AudioWorkletNode) return false;
  try {
    return (await AudioDecoder.isConfigSupported(configuration(format))).supported;
  } catch {
    return false;
  }
}

export class Player {
  /** `fail` gets the text of an error. */
  constructor(fail) {
    this.fail = fail;
    this.volume = 1;
    /** Selected buffer in seconds. `null` for the automatic selection. */
    this.selected = null;
    this.stop();
  }

  get isOn() {
    return this.format !== null;
  }

  async start(format) {
    this.stop();
    this.format = format;
    const context = new AudioContext({ sampleRate: RATE, latencyHint: "playback" });
    this.context = context;
    try {
      await context.audioWorklet.addModule("/worklet.js");
      await context.resume();
    } catch (error) {
      if (this.context === context) this.end(error);
      return;
    }
    // The user can stop the audio before it is ready.
    if (this.context !== context) return;
    this.node = new AudioWorkletNode(context, "buffered-player", { numberOfInputs: 0, outputChannelCount: [2] });
    this.node.port.onmessage = ({ data }) => this.update(data);
    this.gain = new GainNode(context, { gain: this.volume });
    this.node.connect(this.gain).connect(context.destination);
    this.setTarget(this.selected ?? MIN_BUFFER);
    this.prepareDecoder();
  }

  stop() {
    this.format = null;
    this.context?.close();
    if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    this.context = this.node = this.gain = this.decoder = null;
    this.status = null;
    this.target = this.selected ?? MIN_BUFFER;
    this.interruptions = 0;
  }

  end(error) {
    this.stop();
    this.fail(`Audio in the browser: ${error.message}`);
  }

  prepareDecoder() {
    const decoder = new AudioDecoder({
      output: (audio) => {
        const channels = [0, 1].map((planeIndex) => {
          const samples = new Float32Array(audio.numberOfFrames);
          audio.copyTo(samples, { planeIndex, format: "f32-planar" });
          return samples;
        });
        const time = audio.timestamp / 1e6;
        audio.close();
        this.node?.port.postMessage({ channels, time }, channels.map((samples) => samples.buffer));
      },
      error: (error) => { if (this.decoder === decoder) this.end(error); },
    });
    decoder.configure(configuration(this.format));
    this.decoder = decoder;
  }

  /** Audio packet of the program. */
  add(data) {
    if (this.decoder?.state !== "configured") return;
    const time = new DataView(data).getFloat64(8, true);
    this.decoder.decode(new EncodedAudioChunk({ type: "key", timestamp: Math.round(time * 1e6), data: new Uint8Array(data, 16) }));
  }

  /** Removes the audio of the last station. */
  clear() {
    if (!this.decoder) return;
    this.decoder.close();
    this.prepareDecoder();
    this.node.port.postMessage({ clear: true });
  }

  update(status) {
    this.status = status;
    if (status.interruptions > this.interruptions) {
      this.interruptions = status.interruptions;
      if (this.selected === null) this.setTarget(Math.min(2 * this.target, MAX_BUFFER));
    }
  }

  setTarget(seconds) {
    this.target = seconds;
    this.node?.port.postMessage({ target: seconds });
  }

  /** Selects the buffer in seconds, or `null` for the automatic selection. */
  selectBuffer(seconds) {
    this.selected = seconds;
    this.setTarget(seconds ?? MIN_BUFFER);
  }

  setVolume(volume) {
    // The square gives an even change of the loudness, as in the program.
    this.volume = volume ** 2;
    if (this.gain) this.gain.gain.value = this.volume;
  }

  /** Signal time of the audio that you hear now. */
  get heard() {
    if (!this.status || this.status.time === null) return -Infinity;
    const { at, time, isPlaying } = this.status;
    if (!isPlaying) return time;
    const latency = this.context.outputLatency || this.context.baseLatency || 0;
    return time + this.context.currentTime - at - latency;
  }
}

/** Keeps the readings until you hear the audio of the same time. */
export class Timeline {
  /** `now` gives the signal time, or `null` to show all readings immediately. */
  constructor(now) {
    this.now = now;
    this.entries = [];
    this.last = 0;
    setInterval(() => this.release(), 20);
  }

  /** Curves come before the report with their time. */
  add(action, time = Infinity) {
    if (time !== Infinity) {
      this.last = time;
      for (const entry of this.entries) if (entry.time === Infinity) entry.time = time;
    }
    this.entries.push({ action, time, arrival: performance.now() });
    this.release();
  }

  release() {
    const now = this.now();
    const oldest = performance.now() - 1000 * (2 * MAX_BUFFER);
    while (this.entries.length) {
      const [{ action, time, arrival }] = this.entries;
      if (now !== null && time > now && arrival > oldest) return;
      this.entries.shift();
      action();
    }
  }

  clear() {
    this.entries = [];
  }
}
