// Display of Desvio75.

import { Afterglow, PHOSPHOR_COLORS, Phosphor, Plot, IqScope, VectorScope, Waterfall, element } from "/charts.js";
import { Player, Timeline, canPlay } from "/player.js";

const FULL_DEVIATION = 75e3;
/** Full deviation and the measurement uncertainty of 2 kHz in ITU-R SM.1268. */
const SURE_EXCESS = 77e3;
/** Below this peak, the deviation is surely not above 75 kHz. */
const SURELY_BELOW = 73e3;
/** Highest frequency in kHz that the deviation can include. At this value, there is no filter. */
const FULL_BANDWIDTH_KHZ = 100;
const STREAMS = { rf: 1, spectrum: 2, scope: 3, vector: 4, mask: 5, quadrature: 6, audio: 7, receiver: 8, listen: 9, phosphor: 11, phosphor2: 12 };
/** Duration of a USB block. */
const BLOCK_SECONDS = 32768 / 2.4e6;
const PROGRAM_TYPES = [
  "", "News", "Current affairs", "Information", "Sport", "Education", "Drama", "Culture",
  "Science", "Varied", "Pop music", "Rock music", "Easy listening", "Light classical",
  "Serious classical", "Other music", "Weather", "Finance", "Children", "Social affairs",
  "Religion", "Phone in", "Travel", "Leisure", "Jazz", "Country", "National music", "Oldies",
  "Folk music", "Documentary", "Alarm test", "Alarm",
];
const RT_PLUS = { 1: "Title", 2: "Album", 4: "Artist", 9: "Band", 31: "Station (short)", 32: "Station" };

const byId = (id) => document.getElementById(id);
/** Data of this page. The program keeps them in its settings file. With the password for looking only, a change stays
 *  in this browser. */
const store = {
  get: (key, value) => (app.canChange ? null : local.get(`view-${key}`, null)) ?? app.state?.preferences[key] ?? value,
  set: (key, value) => {
    if (!app.canChange) { local.set(`view-${key}`, value); return; }
    if (app.state) app.state.preferences[key] = value;
    send({ command: "prefer", key, value });
  },
};

/** Selections for this browser. They can be different on each computer. */
const local = {
  get: (key, value) => JSON.parse(localStorage.getItem(`mpx-${key}`)) ?? value,
  set: (key, value) => localStorage.setItem(`mpx-${key}`, JSON.stringify(value)),
};
/** True if the page comes from the port for other computers. */
const IS_REMOTE = location.protocol === "https:";

const player = new Player((text) => { showMessage(text); subscribe(); showHeader(); });
/** A reading includes the signal of the last 0.1 s. Without this advance, all readings are too late. */
const READING_TIME = 0.1;
const timeline = new Timeline(() => (player.isOn && app.state?.running ? player.heard + READING_TIME : null));

const app = {
  /** Number of the running program. */
  instance: null,
  fingerprint: null,
  /** False if the password permits only to look. */
  canChange: true,
  state: null, // Condition of the program.
  report: null, // Last results.
  history: [],
  /** One point for each minute of the last 24 hours. */
  longHistory: [],
  /** Number of the last request for them. */
  historyRequest: 0,
  devices: { dongles: [], sound_cards: [], audio_outputs: [] },
  screen: null, // Active screen.
  socket: null,
  /** Levels of the audio output in the last second. */
  audio: [],
  /** Settings that were sent, until the answer comes. */
  requested: null,
};

// ---------- Text ----------

const number = (value, decimals = 1) =>
  value === null || value === undefined || !Number.isFinite(value)
    ? "–" : value.toFixed(decimals).replace(/^-(?=[0.]*$)/, "").replace("-", "−");
const signed = (value, decimals) => (value > 0 ? "+" : "") + number(value, decimals);

/** Units for a deviation. `large` and `small` are the ends of the scales for the full signal and for
 * the subcarriers. */
const UNITS = {
  khz: { name: "kHz", suffix: " kHz", hertz: 1e3, decimals: 2, large: 100, small: 10 },
  percent: { name: "%", suffix: "%", hertz: FULL_DEVIATION / 100, decimals: 1, large: 130, small: 13 },
};
/** Unit that the user selected in the page header. */
const unit = () => UNITS[store.get("unit", "khz")];
const inUnit = (hertz) => hertz / unit().hertz;
const withUnit = (hertz, { hertz: size, decimals, suffix } = unit()) => `${number(hertz / size, decimals)}${suffix}`;
/** Limit value without unnecessary zeros: 75 kHz or 100%. */
const limitText = (hertz) => `${number(inUnit(hertz), 1).replace(".0", "")}${unit().suffix}`;
const deviationText = (hertz) => {
  const other = unit() === UNITS.khz ? UNITS.percent : UNITS.khz;
  return `${withUnit(hertz)} (${withUnit(hertz, other)})`;
};
const yesNo = (value) => (value === null || value === undefined ? "–" : value ? "Yes" : "No");
const duration = (seconds) => {
  const s = Math.floor(seconds);
  const two = (n) => String(n).padStart(2, "0");
  return `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
};

// ---------- Connection ----------

/** Hides a control that changes the program, if the password permits only to look. */
function control(node) {
  node.classList.toggle("not-permitted", !app.canChange);
  return node;
}

function send(request) {
  if (request.command && !app.canChange) return;
  if (app.socket?.readyState === WebSocket.OPEN) app.socket.send(JSON.stringify(request));
}

function subscribe() {
  send({
    subscribe: { streams: app.screen?.streams ?? [], audio: player.format },
    curves_per_second: local.get("curves", IS_REMOTE ? 5 : 10),
  });
}

function connect() {
  const socket = new WebSocket(`${IS_REMOTE ? "wss" : "ws"}://${location.host}/ws`);
  socket.binaryType = "arraybuffer";
  socket.onopen = () => {
    showMessage(null);
    app.screen?.loadHistory?.();
    subscribe();
    send({ command: "find_devices" });
  };
  socket.onmessage = ({ data }) => (typeof data === "string" ? receive(JSON.parse(data)) : receiveFrame(data));
  socket.onclose = () => {
    byId("cpu").textContent = "";
    showMessage("There is no connection to the program. Start it again: desvio75");
    setTimeout(checkProgram, 2000);
  };
  app.socket = socket;
}

/** Connects again, or loads the page again if the program is new or needs the password. */
async function checkProgram() {
  try {
    const answer = await fetch("/instance", { cache: "no-store" });
    const instance = answer.ok ? await answer.text() : null;
    app.instance ??= instance;
    if (answer.status === 401 || instance !== app.instance) location.reload();
    else connect();
  } catch {
    setTimeout(checkProgram, 2000);
  }
}

function receive(message) {
  if (message.type === "certificate") app.fingerprint = message.fingerprint;
  if (message.type === "access") {
    app.canChange = message.can_change;
    document.documentElement.dataset.access = message.can_change ? "full" : "view";
    byId("frequency").readOnly = !message.can_change;
  }
  // The state has the settings that all other messages need.
  if (!app.state && message.type !== "state") return;
  switch (message.type) {
    case "state": {
      const isFirst = !app.state;
      const old = app.state?.settings;
      if (app.state && app.state.session !== message.session) {
        timeline.clear();
        player.clear();
      }
      const isCancelled = app.report?.inspection && app.state.session !== message.session;
      if (app.state?.session !== message.session) {
        app.findings = null;
        app.reading = null;
      }
      app.state = message;
      app.requested = null;
      player.setVolume(volume());
      if (!message.running && !message.is_finished) app.report = null;
      if (isFirst) startScreen();
      if (old?.frequency_mhz !== message.settings.frequency_mhz) showFrequency();
      if (old && (old.frequency_mhz !== message.settings.frequency_mhz || old.source !== message.settings.source)) {
        app.longHistory = [];
        app.screen?.loadHistory?.();
      }
      showMessage(message.error ?? (message.settings_error && `The program cannot store the settings. ${message.settings_error}`)
        ?? (isCancelled ? "The inspection stopped, because the measurements started again." : null));
      showHeader();
      app.screen?.state?.(message, JSON.stringify(old) !== JSON.stringify(message.settings));
      break;
    }
    case "report":
      timeline.add(() => showReport(message), message.clock);
      break;
    case "history":
      timeline.add(() => addHistory(message), timeline.last);
      break;
    case "minute":
      app.longHistory = [...app.longHistory.filter(({ time }) => time > message.point.time - 24 * 3600), message.point];
      app.screen?.history?.(app.history);
      break;
    case "condition":
      app.findings = message.findings;
      app.screen?.condition?.(message.findings);
      break;
    case "reading":
      app.reading = message.reading;
      app.screen?.reading?.(message.reading);
      break;
    case "tone":
      timeline.add(() => app.screen?.tone?.(message), timeline.last);
      break;
    case "log":
      app.screen?.log?.(message.line);
      break;
    case "devices":
      app.devices = message;
      app.screen?.devices?.(message);
      break;
    case "cpu":
      byId("cpu").textContent = `CPU ${number(message.percent, 0)}%`;
      break;
    case "error":
      showMessage(message.message);
      break;
  }
}

function showReport(message) {
  app.report = message;
  app.audio = [...app.audio, message.audio].slice(-10);
  showHeader();
  app.screen?.report?.(message);
}

function addHistory({ full, points }) {
  app.history = full ? points : [...app.history, ...points].slice(-3600);
  app.screen?.history?.(app.history);
}

function receiveFrame(data) {
  if (new DataView(data).getFloat32(0, true) === STREAMS.listen) {
    player.add(data);
    return;
  }
  const values = new Float32Array(data);
  timeline.add(() => app.screen?.frame?.(values[0], values.subarray(1)));
}

/** Start, step and curves of a frame. */
function curves(values) {
  const [start, step, count] = values;
  return { start, step, first: values.slice(3, 3 + count), second: values.slice(3 + count, 3 + 2 * count) };
}

function changeSettings(changes) {
  if (!app.state || !app.canChange) return;
  // A second change can come before the answer to the first one. It must include the first one.
  app.requested = { ...(app.requested ?? app.state.settings), ...changes };
  send({ command: "settings", settings: app.requested });
}

function changeView(changes) {
  if (app.state) send({ command: "view", view: { ...app.state.view, ...changes } });
}

/** Options of the oscilloscopes. The style is for this browser only, because the phosphor display needs
 * much more data. The other ones are the same in all browsers. */
const scopeOptions = () => ({ persistence: 0.8, brightness: 1, glow: 0.5, colors: "theme", ...store.get("phosphor", {}), style: local.get("scope-style", IS_REMOTE ? "lines" : "phosphor") });
const PERSISTENCE = [0.05, 0.1, 0.2, 0.3, 0.5, 0.8, 1.2, 2, 3, 5, 10, null];
const persistenceText = (seconds) => (seconds === null ? "Infinite" : `${seconds} s`);
/** Part of the brightness that a curve loses in one picture. There are 10 pictures in a second. */
const fadingOf = (seconds) => (seconds === null ? 0 : 1 - Math.exp(-0.1 / seconds));

/** Window with the options. Each change has an effect immediately. */
function showScopeOptions() {
  document.querySelector("dialog")?.remove();
  const options = scopeOptions();
  const { view } = app.state;
  const change = (changes) => {
    const { style, ...others } = { ...scopeOptions(), ...changes };
    local.set("scope-style", style);
    store.set("phosphor", others);
    app.screen.scopeOptions?.(scopeOptions());
    subscribe();
    update();
  };
  const slider = (id, list, value, text, apply) => {
    const input = element("input", { id, type: "range", min: 0, max: list.length - 1, step: 1, value: Math.max(0, list.indexOf(value)) });
    const shown = element("output", { htmlFor: id, textContent: text(value) });
    input.oninput = () => { const next = list[input.value]; shown.textContent = text(next); apply(next); };
    return element("div", { className: "slider" }, input, shown);
  };
  const choice = (id, entries, value, apply) => {
    const node = element("select", { id }, ...entries.map(([key, name]) => element("option", { textContent: name, selected: key === value })));
    node.onchange = () => apply(entries[node.selectedIndex][0]);
    return node;
  };
  const row = (name, node, help) => element("div", { className: "option" }, element("strong", { textContent: name }), node, element("small", { className: "muted", textContent: help }));
  const phosphorOnly = element("div", {},
    row("Colors", choice("scope-colors", Object.entries(PHOSPHOR_COLORS), options.colors, (colors) => change({ colors })), "The color scale shows rare values in blue and frequent ones in red."),
    row("Brightness", slider("scope-brightness", [0.25, 0.35, 0.5, 0.7, 1, 1.4, 2, 3, 4, 6], options.brightness, (value) => `× ${value}`, (brightness) => change({ brightness })), "A higher value makes fast parts of the signal visible."),
    row("Glow", slider("scope-glow", [0, 0.25, 0.5, 0.75, 1], options.glow, (value) => (value ? `${100 * value}%` : "Off"), (glow) => change({ glow })), "Light around the beam, as on a glass screen. Off gives the sharpest picture."),
    control(row("Points", choice("scope-resolution", [["coarse", "320 × 112"], ["normal", "640 × 224"], ["fine", "960 × 336"]], view.scope_resolution, (scope_resolution) => changeView({ scope_resolution })), "For all browsers. With 10 pictures in a second, each oscilloscope needs 0.4, 1.4 or 3.2 MB/s.")));
  const update = () => { phosphorOnly.hidden = scopeOptions().style !== "phosphor"; };
  const dialog = element("dialog", { className: "card options" },
    element("h2", { textContent: "Oscilloscope display" }),
    row("Style", choice("scope-style", [["phosphor", "Phosphor (all sweeps)"], ["lines", "Lines (one sweep in each picture)"]], options.style, (style) => change({ style })), "For this browser. Phosphor shows the full signal, also short peaks. Lines needs less data and is better for a slow connection."),
    row("Persistence", slider("scope-persistence", PERSISTENCE, options.persistence, persistenceText, (persistence) => change({ persistence })), "Time until the brightness is 37%. Infinite keeps all points until you click Clear. It has no effect on Lines in the screen Scope."),
    phosphorOnly,
    element("div", { className: "actions" }, button("Clear", () => app.screen.clearScopes?.()),
      button("Standard values", () => { store.set("phosphor", {}); changeView({ scope_resolution: "normal" }); dialog.remove(); change({}); showScopeOptions(); }),
      button("Close", () => dialog.remove())));
  dialog.onclose = () => dialog.remove();
  document.body.append(dialog);
  update();
  dialog.show();
}

/** The oscilloscopes start again only if this value changes. */
const curvesKey = ({ session, running, view }) => JSON.stringify([session, running, view]);

/** Time of all oscilloscopes. */
const scopeTime = (view, label) => {
  const node = viewSelect(label, [0.2, 0.5, 1, 2, 5, 10, 20, 50, 100].map((ms) => [ms, `${ms} ms`]), view.scope_ms, (scope_ms) => changeView({ scope_ms }));
  node.title = "Time of all oscilloscopes";
  return node;
};

// ---------- Header ----------

function showMessage(text) {
  byId("message").hidden = !text;
  byId("message").textContent = text ?? "";
}

function showFrequency() {
  const input = byId("frequency");
  input.value = app.state.settings.frequency_mhz.toFixed(2).replace(/0$/, "");
  input.setAttribute("aria-invalid", "false");
  showFavorites();
}

function showHeader() {
  const { report, state } = app;
  const highest = report && Math.max(report.deviation.positive, report.deviation.negative);
  const lamps = [
    [`> ${limitText(FULL_DEVIATION)}`, highest > FULL_DEVIATION, (report && deviationState(highest, report)) || "warning"],
    ["Converter limit", report?.input.clipped_percent > 0, "critical"],
    ["Audio clipping", app.audio.some((audio) => audio?.is_clipped), "critical"],
    ["Lost samples", report?.input.lost_seconds > 0, "critical"],
    ["Alarm", state?.monitoring.active.length > 0, "critical"],
  ];
  byId("lamps").replaceChildren(...lamps.map(([name, on, alarm]) =>
    element("li", { className: `lamp ${on ? `alarm ${alarm}` : ""}`, textContent: name })));
  byId("run").textContent = state?.running ? "■ Stop" : "▶ Start";
  const isStopped = Boolean(state) && !state.running && !state.is_finished && !state.calibration && state.test_progress === null;
  byId("run").classList.toggle("primary", isStopped);
  const isListening = IS_REMOTE ? player.isOn : Boolean(state?.listening);
  byId("play").textContent = isListening ? "■ Mute" : "▶ Listen";
  byId("play").setAttribute("aria-pressed", String(isListening));
  if (state) {
    byId("unit").value = store.get("unit", "khz");
    byId("audio-channels").value = state.settings.audio.channels;
    byId("audio-low-pass").value = String(state.settings.audio.low_pass_khz);
    const scale = byId("audio-full-scale");
    if (document.activeElement !== scale || scale.value === "") scale.value = state.settings.audio.full_scale_khz;
    if (!byId("volume").matches(":active")) byId("volume").value = volume();
  }
  byId("status").textContent = !state ? "" : [
    !app.canChange && "View only",
    isStopped && "Stopped",
    player.isOn && bufferText(),
    { rtl_sdr: "RTL-SDR", simulator: "Simulator", sound_card: "Sound card", file: "File" }[state.settings.source],
    state.settings.source === "rtl_sdr" && `Dongle tuned to ${number(state.settings.frequency_mhz - state.settings.offset_khz / 1e3, 3)} MHz`,
    report && `Time ${duration(report.time)}`,
    state.monitoring.settings.logs && (state.monitoring.settings.rotates ? "Log of all stations" : "Log"),
    state.running && report?.recordings.length > 0 && "Recording",
    report?.inspection && `Inspection ${duration(report.inspection.seconds)} of ${duration(report.inspection.total)}`,
    state.is_finished && "End of the file",
    report?.input.gain != null && `Gain ${number(report.input.gain)} dB (${state.settings.gain === null ? "automatic" : "manual"})`,
    report?.reflection && `Converter peak ${number(report.input.converter_peak_dbfs)} dBFS`,
    report?.reflection && (report.input.level ? "Level calibrated" : "Level not calibrated"),
  ].filter(Boolean).join("  ·  ");
}

/** The speaker is that of the computer with the program. Other computers get the audio in the browser. */
const AUDIO_OUTPUTS = IS_REMOTE ? [["opus_64", "Opus 64"], ["opus_128", "Opus 128"], ["opus_256", "Opus 256"], ["flac", "FLAC"]] : [["speaker", "Speaker"]];
const audioOutput = () => {
  if (!IS_REMOTE) return "speaker";
  const stored = local.get("output", null);
  // Earlier versions had the speaker in this list.
  return AUDIO_OUTPUTS.some(([value]) => value === stored) ? stored : "opus_128";
};
const bufferText = () => (player.status?.isPlaying ? `Buffer ${number(player.status.waiting)} s` : `Buffer ${number(player.status?.waiting ?? 0)} of ${number(player.target)} s`);

async function logOut() {
  await fetch("/logout", { method: "POST" });
  location.reload();
}

/** Starts or stops the audio in this browser. */
async function playHere(format) {
  if (format) await player.start(format);
  else player.stop();
  subscribe();
  showHeader();
}

function startAudioOutput() {
  const node = byId("audio-output");
  node.replaceChildren(...AUDIO_OUTPUTS.map(([value, textContent]) => element("option", { value, textContent })));
  node.value = audioOutput();
  node.onchange = () => {
    const wasOn = player.isOn;
    local.set("output", node.value);
    if (wasOn) playHere(node.value);
    showHeader();
  };
  for (const option of IS_REMOTE ? node.options : []) {
    canPlay(option.value).then((possible) => {
      option.disabled = !possible;
      if (!possible) option.textContent += " (not in this browser)";
    });
  }
  player.selectBuffer(local.get("buffer", null));
  byId("play").onclick = () => {
    if (IS_REMOTE) playHere(player.isOn ? null : audioOutput());
    else send({ command: "listen", on: !app.state?.listening });
  };
}

const AUDIO_CHANNELS = [["stereo", "L | R"], ["swapped", "R | L"], ["sum", "M | M"], ["difference", "S | S"], ["phase_test", "T | T"], ["left", "L | L"], ["right", "R | R"]];
const AUDIO_LOW_PASS = [...[15, 16, 17, 17.5, 18, 20].map((khz) => [khz, `${khz} kHz`]), [null, "Off"]];

/** With the password for looking only, each browser has its own volume. */
const volume = () => (app.canChange ? null : store.get("volume")) ?? app.state.settings.audio.volume;

function changeAudio(changes) {
  if (!app.state) return;
  const { audio } = app.requested ?? app.state.settings;
  // The same settings again would start the measurements again.
  if (Object.entries(changes).every(([key, value]) => audio[key] === value)) return;
  changeSettings({ audio: { ...audio, ...changes } });
}

/** Connects a selection of the page header with one of the audio settings. */
function audioChoice(id, key, options) {
  byId(id).replaceChildren(...options.map(([value, textContent]) => element("option", { value: String(value), textContent })));
  byId(id).onchange = ({ target }) => {
    changeAudio({ [key]: options[target.selectedIndex][0] });
  };
}

function tune(mhz) {
  changeSettings({ frequency_mhz: Number(mhz.toFixed(3)) });
}

/** The point is optional: 951 is 95.1 MHz, and 1045 is 104.5 MHz. */
function parseFrequency(text) {
  const value = Number(text.replace(",", "."));
  if (!Number.isFinite(value) || value <= 0) return null;
  let result = value;
  while (!/[.,]/.test(text) && result > 130) result /= 10;
  return result >= 24 && result <= 1700 ? result : null;
}

function showFavorites() {
  const current = app.state?.settings.frequency_mhz;
  const favorites = store.get("favorites", []);
  byId("favorite").textContent = favorites.includes(current) ? "★" : "☆";
  byId("favorites").replaceChildren(...favorites.map((mhz) => element("button", {
    type: "button", textContent: mhz.toFixed(1), onclick: () => tune(mhz),
  })));
}

function startHeader() {
  const input = byId("frequency");
  byId("tune").onsubmit = (event) => {
    event.preventDefault();
    const mhz = parseFrequency(input.value);
    input.setAttribute("aria-invalid", String(mhz === null));
    if (mhz !== null) { tune(mhz); input.blur(); }
  };
  input.onkeydown = (event) => {
    const step = { ArrowUp: 0.1, ArrowDown: -0.1, PageUp: 1, PageDown: -1 }[event.key];
    if (step && app.state) {
      event.preventDefault();
      tune(app.state.settings.frequency_mhz + step);
    } else if (event.key === "Escape") {
      showFrequency();
      input.blur();
    }
  };
  input.onfocus = () => input.select();
  byId("favorite").onclick = () => {
    const current = app.state?.settings.frequency_mhz;
    if (!current) return;
    const list = store.get("favorites", []);
    store.set("favorites", list.includes(current)
      ? list.filter((mhz) => mhz !== current) : [...list, current].sort((a, b) => a - b));
    showFavorites();
  };
  byId("run").onclick = () => send({ command: app.state?.running ? "stop" : "start" });
  startAudioOutput();
  audioChoice("audio-channels", "channels", AUDIO_CHANNELS);
  audioChoice("audio-low-pass", "low_pass_khz", AUDIO_LOW_PASS);
  byId("audio-full-scale").onchange = ({ target }) => {
    if (target.value) changeAudio({ full_scale_khz: Number(target.value) });
    else showHeader();
  };
  byId("volume").oninput = ({ target }) => {
    const value = Number(target.value);
    if (app.canChange) { changeAudio({ volume: value }); return; }
    store.set("volume", value);
    player.setVolume(value);
  };
  byId("log-out").onclick = logOut;
  byId("unit").onchange = ({ target }) => {
    store.set("unit", target.value);
    openScreen(app.screenName);
    showHeader();
  };
  byId("theme").onclick = () => {
    const theme = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = theme;
    store.set("theme", theme);
    openScreen(app.screenName);
  };
}

// ---------- Parts of the screens ----------

const card = (title, ...children) => element("section", { className: "card" },
  element("h2", {}, ...[title].flat()), ...children);

const button = (text, onclick, title = "") => element("button", { type: "button", textContent: text, onclick, title });

function select(label, options, value, onchange) {
  const node = element("select", {}, ...options.map(([id, name]) =>
    element("option", { value: String(id), textContent: name, selected: id === value })));
  node.onchange = () => onchange(options[node.selectedIndex][0]);
  return element("label", {}, label, node);
}

/** Selection of a signal or a time, which is the same in all browsers. */
function viewSelect(label, options, value, onchange) {
  const node = select(label, options, value, onchange);
  node.lastChild.disabled = !app.canChange;
  return node;
}

const legend = (...entries) => element("div", { className: "legend" }, ...entries.map(([name, tone]) => {
  const key = element("i");
  key.style.background = `var(--${tone})`;
  return element("span", {}, key, name);
}));

/** Clock of the station: "2026-12-28T20:03-03:00" is "2026-12-28 20:03 (UTC−3)". */
const clockText = (time) => time && time.replace(/^(.+)T(.+)([+-])(\d\d):(\d\d)$/, (_, date, clock, sign, hours, minutes) => {
  const offset = `${Number(hours)}${minutes === "00" ? "" : `:${minutes}`}`;
  return `${date} ${clock} (UTC${offset === "0" ? "" : (sign === "-" ? "−" : "+") + offset})`;
});
const clockTitle = (time) => `Clock of the station (RDS)${time ? `: ${time}` : ""}`;

/** Table with changing values. Each row is [name, function of the report, true for text, function for the tooltip]. */
class Values {
  constructor(rows) {
    this.rows = rows.map(([name, read, isText, title]) => {
      const cell = element("td", { className: isText ? "text" : "", textContent: "–" });
      return { cell, read, title, node: element("tr", {}, element("th", { textContent: name }), cell) };
    });
    this.node = element("table", {}, element("tbody", {}, ...this.rows.map((row) => row.node)));
  }

  show(report) {
    for (const { cell, read, title } of this.rows) {
      cell.textContent = read(report) || "–";
      if (title) cell.title = title(report);
    }
  }
}

/** Meter with a bar, or with a needle if the range has positive and negative values. */
class Meter {
  constructor({ name, unit, min, max, zones = [], limit, needle, decimals = 1, scale = "" }) {
    Object.assign(this, { min, max, limit, needle, decimals });
    this.text = element("span");
    this.amount = element("div", { className: needle ? "needle" : "amount" });
    this.over = element("div", { className: "over" });
    this.hold = element("div", { className: "hold", hidden: true });
    this.status = element("div", { className: "status" });
    const bar = element("div", { className: "bar" });
    for (const [start, end] of zones) {
      const area = element("div", { className: "zone" });
      area.style.left = `${this.part(start)}%`;
      area.style.width = `${this.part(end) - this.part(start)}%`;
      bar.append(area);
    }
    bar.append(this.amount, this.over, this.hold);
    this.scale = element("div", { className: "scale", textContent: scale });
    this.node = element("div", { className: "meter" },
      element("div", { className: "name", textContent: name }),
      element("div", { className: "value" }, this.text, element("small", { textContent: ` ${unit}` })),
      bar, this.scale, this.status);
  }

  part(value) {
    return Math.max(0, Math.min(100, ((value - this.min) / (this.max - this.min)) * 100));
  }

  show(value, [state, text] = ["", ""], hold) {
    const valid = value !== null && value !== undefined && Number.isFinite(value);
    this.text.textContent = valid ? number(value, this.decimals) : "–";
    this.amount.hidden = !valid;
    const end = valid ? this.part(value) : 0;
    const limit = this.limit === undefined ? 100 : this.part(this.limit);
    if (this.needle) {
      this.amount.style.left = `${end}%`;
    } else {
      this.amount.style.width = `${Math.min(end, limit)}%`;
      this.over.style.left = `${limit}%`;
      this.over.style.width = `${Math.max(0, end - limit)}%`;
    }
    this.hold.hidden = hold === undefined || !valid;
    if (!this.hold.hidden) this.hold.style.left = `calc(${this.part(hold)}% - 2px)`;
    this.node.dataset.state = state;
    this.status.className = `status ${valid ? state : ""}`;
    this.status.textContent = valid ? text : "No value";
  }
}

/** Below 1%, there is only noise, and the modulation has no meaning. */
const scaText = (sca) => sca && `${number(sca.frequency / 1e3, 1)} kHz: ` + (sca.injection < 750 ? "none"
  : `${withUnit(sca.injection)}, modulation ${withUnit(sca.modulation, UNITS.khz)}`);
/** The data hides the difference between a phase and the same phase plus 180°. From −45° to 135°, the angles near
    0° and near 90° have no step. */
const rdsAngle = (phase) => (phase !== null && phase < -45 ? phase + 180 : phase);
/** IEC 62106 permits both phases, with a tolerance of 10°. */
const rdsPhaseState = (angle) => {
  const [distance, name] = Math.abs(angle) < Math.abs(angle - 90) ? [Math.abs(angle), "In phase (0°)"] : [Math.abs(angle - 90), "In quadrature (90°)"];
  // The measurement has an uncertainty of 1°.
  return distance <= 9 ? ["good", name] : distance <= 11 ? ["warning", `${name}, at the limit`] : ["warning", "Not 0° or 90°"];
};
const rdsPhaseText = ({ rds: { phase } }) => {
  const angle = rdsAngle(phase);
  return angle !== null && `${number(angle)}°, ${rdsPhaseState(angle)[1].toLowerCase()}`;
};
/** Between the limit and the limit with the uncertainty, it is not sure that the station has too much deviation. */
const deviationState = (peak, report) => {
  const { isClean, isComplete } = accuracy(report);
  if (peak > SURE_EXCESS) return isClean ? "critical" : "warning";
  if (peak > SURELY_BELOW) return "warning";
  return isClean && isComplete ? "good" : "";
};
const DEVIATION_RESULTS = { good: "Below the limit", warning: "Not sure (± 2 kHz)", critical: "Above the limit", "": "No sure result" };
/**
 * Quality of the measurement. It is clean if noise, reflections and errors of the receiver have no important
 * effect. It is complete if no setting makes the peaks too low. Only then, a good result is possible.
 */
function accuracy({ reflection, carrier_to_noise: noise, input }) {
  const { bandwidth_khz: filter, deviation_bandwidth_khz: range, peak_response: response } = app.state.settings;
  return {
    isClean: !(input.clipped_percent > 0) && !(input.lost_seconds > 0) && (!reflection || (noise >= GOOD_NOISE && reflection.suitable === true)),
    // The user typed the level of an MPX source, thus the program cannot know if it is correct.
    isComplete: Boolean(reflection) && filter >= 300 && range >= FULL_BANDWIDTH_KHZ && response === "Instant",
  };
}
/** Result for a value with an uncertainty. `states` are the results inside, near and outside the limits. */
const limitState = (report, value, min, max, uncertainty) => {
  const distance = Math.min(value - min, max - value);
  if (distance < -uncertainty) return "outside";
  if (distance < uncertainty) return "near";
  return accuracy(report).isClean ? "inside" : "unknown";
};
const LIMIT_STATES = { inside: ["good", "Correct"], near: ["warning", "Not sure, at the limit"], outside: ["warning", "Out of range"], unknown: ["", "No sure result (reception)"] };
/** Uncertainty of the pilot and RDS levels in Hz, and of the MPX power in dB. */
const LEVEL_UNCERTAINTY = 100;
const POWER_UNCERTAINTY = 0.2;
/** A lower PSR in dB shows strong compression. */
const GOOD_PSR = 8;
const psrState = (psr) => (psr === null ? "" : psr >= GOOD_PSR ? "good" : "warning");
/** Background for the clarity of speech, from red for 0% to green for 100%. */
const clarityColor = (percent) => `hsl(${8 + 0.9 * percent} 85% ${36 - 0.08 * percent}%)`;
/** C/N in dB. In the simulation (see accuracy.md), the noise adds less than 2 kHz to the peaks from the first value.
    Below the second value, it also changes the MPX power by more than 0.2 dB, and the RDS data has errors. */
const [GOOD_NOISE, USABLE_NOISE] = [40, 20];
const noiseState = (db) => (db === null ? "" : db >= GOOD_NOISE ? "good" : db >= USABLE_NOISE ? "warning" : "critical");
/** Peak at the converter in dBFS. Above it, the samples are at the limit. */
const OVERLOAD = -0.1;
/** Highest normal AM of the pilot in percent, as in the screen Condition. */
const HIGH_PILOT_AM = 3;
const within = (ok, good, bad) => (ok ? ["good", good] : ["warning", bad]);
const historyColumns = (points, key, scale = 1) =>
  points.map((point) => (point[key] === null ? NaN : point[key] * scale));

/** Curve of one or more history values. The newest value is at the right side. */
function showHistory(plot, points, seconds, entries) {
  const end = points.at(-1)?.time ?? 0;
  const visible = points.filter((point) => point.time > end - seconds);
  const xs = visible.map((point) => (point.time - end) / 60);
  plot.x.min = -seconds / 60;
  const dx = 1 / 60;
  plot.show(entries.map(([name, tone, key, scale]) => (
    { name, color: tone, xs, dx, x0: xs[0] ?? 0, y: historyColumns(visible, key, scale) })));
}

/** Gets the last 24 hours of the station. New minutes can come before the answer. */
async function loadLongHistory() {
  const request = ++app.historyRequest;
  const answer = await fetch("/history").catch(() => null);
  const points = answer?.ok ? await answer.json() : [];
  if (request !== app.historyRequest || !points.length) return;
  const last = points.at(-1).time;
  app.longHistory = [...points, ...app.longHistory.filter(({ time }) => time > last)];
  app.screen?.history?.(app.history);
}

/** Curves of the last hours, with the range of the values in each minute. The axis shows the local time. */
function showLongHistory(plot, seconds, entries) {
  const minutes = seconds / 60;
  const now = Math.floor(Date.now() / 60e3);
  // A minute without a result makes a gap.
  const rows = new Array(minutes).fill(null);
  for (const point of app.longHistory) {
    const index = point.time / 60 - now + minutes;
    if (index >= 0 && index < minutes) rows[index] = point;
  }
  const column = (part, key, scale = 1) => rows.map((row) => (row?.[part][key] ?? null) === null ? NaN : row[part][key] * scale);
  plot.show(entries.map(([name, tone, key, scale]) => (
    { name, color: tone, isRange: true, alpha: 0.8, x0: now - minutes, dx: 1, low: column("low", key, scale), high: column("high", key, scale) })));
}

/** The time axis of a graph: minutes before now, or the local time for more than one hour. */
function setTimeAxis(plot, seconds) {
  const clock = (minute) => new Date(minute * 60e3).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (seconds <= LONGEST_SHORT_HISTORY) {
    Object.assign(plot, { x: { ...minutesAxis(), min: -seconds / 60 }, xUnit: "min" });
    return;
  }
  const end = Math.floor(Date.now() / 60e3);
  const step = seconds > 6 * 3600 ? 120 : 60;
  // The marks are at full local hours.
  const offset = new Date().getTimezoneOffset();
  const first = Math.ceil((end - seconds / 60 - offset) / step) * step + offset;
  Object.assign(plot, { x: { min: end - seconds / 60, max: end, label: "Time", ticks: steps(first, end, step), format: clock, read: clock }, xUnit: "" });
}

const deviationAxis = (max, min = 0) => ({ min, max, label: `Deviation (${unit().name})` });
const minutesAxis = () => ({ min: -5, max: 0, label: "Time (minutes)" });
const historyTimes = [[120, "2 minutes"], [300, "5 minutes"], [900, "15 minutes"], [3600, "1 hour"], [6 * 3600, "6 hours"], [24 * 3600, "24 hours"]];
/** Longer times use one point for each minute. */
const LONGEST_SHORT_HISTORY = 3600;

// ---------- Screens ----------

const powerLimitText = ({ power_limit_db: limit }) => `Limit ${number(limit, 1)} dBr${limit === 0 ? " (BS.412)" : ""}`;

function overview() {
  const expert = store.get("expert", false);
  const { name, decimals, large, small } = unit();
  const subcarrierMeter = (title, min, max) => new Meter({
    name: title, unit: name, min: 0, max: small, zones: [[inUnit(min), inUnit(max)]], decimals, scale: `Correct: ${limitText(min)} to ${limitText(max)}`,
  });
  const meters = {
    deviation: new Meter({ name: "Deviation (peak, 1 s)", unit: name, min: 0, max: large, limit: inUnit(FULL_DEVIATION), decimals: 1, scale: `Limit ${limitText(FULL_DEVIATION)}` }),
    power: new Meter({ name: "MPX power (60 s)", unit: "dBr", min: -12, max: 12, limit: 0, decimals: 2 }),
    pilot: subcarrierMeter("Pilot level", 6e3, 7.5e3),
    rds: subcarrierMeter("RDS level", 1e3, 7.5e3),
    pilotAm: new Meter({ name: "Pilot AM", unit: "%", min: 0, max: 20, zones: [[0, HIGH_PILOT_AM]], decimals: 2, scale: `Below ${HIGH_PILOT_AM}% is normal. Clipping of the MPX signal and reflections increase it` }),
    subcarrier: new Meter({ name: "38 kHz phase", unit: "°", min: -15, max: 15, zones: [[-3, 3]], needle: true, decimals: 1, scale: "Correct: 0° ± 3°" }),
    phase: new Meter({ name: "RDS phase", unit: "°", min: -45, max: 135, zones: [[-10, 10], [80, 100]], needle: true, decimals: 1, scale: "Correct: 0° or 90°, ± 10°" }),
    level: new Meter({ name: "Input level", unit: "dBFS", min: -60, max: 0, decimals: 1, scale: "0 dBFS is the converter limit" }),
    dbuv: new Meter({ name: "Input level", unit: "dBµV", min: 0, max: 110, zones: [[60, 110]], decimals: 1, scale: "SM.1268: 60 dBµV or more" }),
  };
  const plot = new Plot({ x: minutesAxis(), y: deviationAxis(large), unit: name, xUnit: "min" });
  plot.lines = [{ y: inUnit(FULL_DEVIATION), name: `Limit ${limitText(FULL_DEVIATION)}` }];
  const power = new Plot({ x: minutesAxis(), y: { min: -12, max: 12, label: "MPX power (dBr)" }, unit: "dBr", xUnit: "min" });
  const d = (key) => (r) => deviationText(r.deviation[key]);
  const level = (key) => (r) => {
    const { peak, rms_db: rms, rms_deemphasized_db: soft } = r.stereo[key];
    return `${withUnit(peak)}, ${number(rms)} dB, ${number(soft)} dB`;
  };
  const tables = [
    ["Carrier", new Values([
      ["Carrier offset", (r) => `${signed(r.carrier_offset, 1)} Hz`],
      ["C/N in 200 kHz (estimate)", (r) => `${number(r.carrier_to_noise)} dB`],
      ["AM noise", (r) => r.reflection && `${number(r.reflection.am_noise_db)} dB`],
      ["Synchronous AM", (r) => r.reflection && `${number(r.reflection.synchronous_am_db)} dB`],
      ["Reflections: AM depth", (r) => r.reflection && `${number(r.reflection.am_depth)}%`],
      ["Location", (r) => r.reflection && (r.reflection.suitable === null ? "Needs 10 s" : r.reflection.suitable ? "Suitable" : "NOT suitable")],
    ])],
    ["Deviation", new Values([
      ["Positive peak", d("positive")], ["Negative peak", d("negative")],
      ["Average of the peaks", d("average")], ["Lowest peak", d("minimum")], ["Highest since reset", d("hold")],
      [`Blocks above ${limitText(FULL_DEVIATION)}`, (r) => String(r.statistics.overshoots)],
      [`Samples above ${limitText(SURE_EXCESS)}`, (r) => `${((100 * r.statistics.samples_above_limit) / Math.max(1, r.statistics.samples)).toFixed(6)}%`],
      ["MPX power, 1 s", (r) => `${number(r.power.one_second, 2)} dBr`],
      ["MPX power, maximum", (r) => `${number(r.power.maximum, 2)} dBr`],
    ])],
    [["Audio channels ", element("small", { textContent: "peak, RMS, RMS with de-emphasis" })], new Values([
      ["Left", level("left")], ["Right", level("right")], ["(L+R)/2", level("sum")], ["(L−R)/2", level("difference")],
      ["L/R difference", (r) => `${number(r.stereo.separation_db)} dB`],
      ["Sum/difference", (r) => `${number(r.stereo.crosstalk_db)} dB`],
      ["Remaining 38 kHz", (r) => `${number(r.stereo.subcarrier_db)} dB`],
    ])],
    ["Subcarriers", new Values([
      ["Pilot frequency", (r) => r.pilot.present && `${number(r.pilot.frequency, 3)} Hz`],
      ["RDS S/N", (r) => `${number(r.rds.snr_db)} dB`],
      ["RDS phase", rdsPhaseText],
      ["RDS lock to the pilot", (r) => yesNo(r.rds.locked)],
      ...[0, 1, 2].map((n) => [`RDS2 at ${[66.5, 71.25, 76][n]} kHz`, (r) => r.rds2[n] && (r.rds2[n].status === "none" ? "None" : withUnit(r.rds2[n].deviation))]),
      ...[0, 1].map((n) => [`SCA ${n + 1}`, (r) => scaText(r.sca[n])]),
    ])],
  ];
  const details = element("div", { className: "columns", hidden: !expert }, ...tables.map(([title, table]) => card(title, table.node)));
  const toggle = button(expert ? "Simple view" : "Expert view", () => {
    details.hidden = !details.hidden;
    store.set("expert", !details.hidden);
    toggle.textContent = details.hidden ? "Expert view" : "Simple view";
  });
  const summary = element("span", { className: "readout muted" });
  return {
    node: element("div", { className: "screen" },
      element("div", { className: "toolbar" }, toggle,
        control(button("Reset", () => send({ command: "reset" }), "Starts the maximum values and statistics again")), summary),
      element("div", { className: "columns" },
        card("Modulation", meters.deviation.node, meters.power.node),
        card("Subcarriers", meters.pilot.node, meters.pilotAm.node, meters.rds.node),
        card("Phase and level", meters.subcarrier.node, meters.phase.node, meters.level.node, meters.dbuv.node)),
      details,
      element("div", { className: "columns" },
        card("Peak deviation", legend(["Positive", "series-1"], ["Negative", "series-2"]), plot.node),
        card("MPX power", legend(["60 s", "series-1"], ["1 s", "series-2"]), power.node))),
    state({ settings }) {
      const text = powerLimitText(settings);
      meters.power.limit = settings.power_limit_db;
      meters.power.scale.textContent = text;
      power.lines = [{ y: settings.power_limit_db, name: text }];
    },
    report(r) {
      const { deviation: dev, statistics, power: p, pilot, rds, stereo, reflection } = r;
      const known = r.carrier_offset !== null;
      meters.deviation.show(known ? inUnit(dev.peak) : null,
        [deviationState(dev.peak, r), DEVIATION_RESULTS[deviationState(dev.peak, r)]], inUnit(dev.hold));
      const powerState = limitState(r, p.sixty_seconds, -Infinity, app.state.settings.power_limit_db, POWER_UNCERTAINTY);
      meters.power.show(p.sixty_seconds, p.window_seconds < 60 ? ["", `Only ${p.window_seconds} s available`]
        : powerState === "inside" ? ["good", "Below the limit"] : powerState === "outside" ? ["warning", "Above the limit"] : LIMIT_STATES[powerState]);
      meters.pilot.show(pilot.present ? inUnit(pilot.deviation) : null, LIMIT_STATES[limitState(r, pilot.deviation, 6e3, 7.5e3, LEVEL_UNCERTAINTY)]);
      // The filters need the first second. Noise and reflections also increase the value.
      const isNoisy = r.carrier_to_noise !== null && r.carrier_to_noise < 35;
      meters.pilotAm.show(known && pilot.present ? pilot.am_percent : null, within(pilot.am_percent <= HIGH_PILOT_AM, "Normal",
        isNoisy ? "High, there is noise" : reflection?.suitable === false ? "High, there are reflections" : "High, clipping is probable"));
      meters.rds.show(rds.status === "none" ? null : inUnit(rds.deviation),
        rds.status === "weak" ? ["warning", "Weak, not accurate"] : LIMIT_STATES[limitState(r, rds.deviation, 1e3, 7.5e3, LEVEL_UNCERTAINTY)]);
      meters.subcarrier.show(stereo.subcarrier_phase, within(Math.abs(stereo.subcarrier_phase) <= 3, "Correct", "Out of range"));
      const angle = rdsAngle(rds.phase);
      meters.phase.show(angle, rdsPhaseState(angle));
      const calibrated = r.input.level;
      meters.level.node.hidden = Boolean(calibrated) || !reflection;
      meters.dbuv.node.hidden = !calibrated;
      if (calibrated) {
        const quality = calibrated.status === "calibrated" ? `± ${number(calibrated.uncertainty)} dB` : "Estimated";
        meters.dbuv.show(calibrated.dbuv, within(calibrated.dbuv >= 60, quality, `Low, ${quality}`));
      } else if (reflection) {
        meters.level.show(reflection.level_dbfs, ["", "Not calibrated"]);
      }
      summary.textContent = known ? `Statistics since ${duration(statistics.seconds)}` : "The measurement starts…";
      if (!details.hidden) tables.forEach(([, table]) => table.show(r));
    },
    history(points) {
      showHistory(plot, points, 300, [["Positive", "series-1", "positive", inUnit(1)], ["Negative", "series-2", "negative", inUnit(1)]]);
      showHistory(power, points, 300, [["60 s", "series-1", "power_60s"], ["1 s", "series-2", "power"]]);
    },
  };
}

/** Average and highest values of a spectrum. */
class Trace {
  constructor() { this.reset(); }

  reset() { Object.assign(this, { mean: null, highest: null }); }

  add(mean, highest, count) {
    if (this.mean?.length !== mean.length) this.reset();
    const power = mean.map((db) => 10 ** (db / 10));
    this.mean = this.mean ? this.mean.map((old, n) => (Number.isNaN(old) ? power[n] : old + (power[n] - old) / count)) : power;
    this.highest = this.highest ? this.highest.map((old, n) => Math.max(old, highest[n])) : highest;
  }

  get decibels() { return this.mean.map((power) => 10 * Math.log10(power)); }
}

const SIGNALS = [["mpx", "MPX"], ["left", "Left"], ["right", "Right"], ["sum", "(L+R)/2"], ["difference", "(L−R)/2"], ["quadrature", "Quadrature"], ["rds", "RDS data"]];
/** Parts of the audio range with their upper edge in Hz. The first one starts at 20 Hz. */
const AUDIO_PARTS = [["Sub", 80], ["Low", 300], ["Low-Mid", 600], ["Mid", 2e3], ["Hi-Mid", 6e3], ["High", 12e3], ["Air", 20e3]];
/** Slope of the audio spectrum around 1 kHz in dB per octave. Music is then approximately a horizontal line. */
const AUDIO_SLOPE = 4.5;
/** Curves for each selection of AUDIO_CHANNELS. The first one is in front. */
const AUDIO_CURVES = {
  stereo: ["Left", "Right"], swapped: ["Right", "Left"], sum: ["(L+R)/2"], difference: ["(L−R)/2"],
  phase_test: ["38 kHz phase test"], left: ["Left"], right: ["Right"],
};
const curveColor = (name) => (name === "Right" ? "series-2" : "series-1");
/** Distance between two FM channels in MHz. */
const CHANNEL = 0.2;
const steps = (first, last, step) => Array.from({ length: Math.max(0, Math.floor((last - first) / step + 1e-6) + 1) }, (_, n) => first + n * step);

const deviationLimits = () => [["+", 1], ["−", -1]].map(([sign, factor]) => (
  { y: factor * inUnit(FULL_DEVIATION), name: sign + limitText(FULL_DEVIATION) }));
/** Lowest and highest values of the oscilloscope in the selected unit. The program sends kHz. */
const scopeCurves = (values) => {
  const [step, count] = values;
  const [low, high] = [2, 2 + count].map((start) => values.slice(start, start + count).map((khz) => inUnit(khz * 1e3)));
  return { step, count, low, high };
};

/** Vertical or horizontal bar with a color for each value. */
class ColorBar {
  /** `scale` has a value and its place in percent for each point, and is linear between two points. `colors` has a
   *  value and its color for each point, with a gradient between two points. */
  constructor({ name, scale, colors, vertical = false }) {
    this.position = (value) => {
      const next = Math.max(1, scale.findIndex(([x]) => value <= x));
      const [[low, start], [high, end]] = value > scale.at(-1)[0] ? scale.slice(-2) : [scale[next - 1], scale[next]];
      return start + ((end - start) * (value - low)) / (high - low);
    };
    this.vertical = vertical;
    this.amount = element("div", { className: "amount" });
    this.mark = element("div", { className: "mark", hidden: true });
    this.value = element("b", { textContent: "–" });
    this.name = element("span", { textContent: name });
    this.node = element("div", { className: `color-bar ${vertical ? "vertical" : ""}` },
      ...(vertical ? [this.value] : []),
      element("div", { className: "track" }, this.amount, this.mark), this.name);
    this.setColors(colors);
  }

  setColors(colors) {
    const stops = colors.map(([value, name]) => `${name.startsWith("#") ? name : `var(--${name})`} ${this.position(value)}%`);
    this.node.style.setProperty("--colors", `linear-gradient(to ${this.vertical ? "top" : "right"}, ${stops.join(", ")})`);
  }

  show(value, mark = null, text = "") {
    const part = (x) => Math.max(0, Math.min(100, this.position(x) || 0));
    const rest = 100 - (Number.isFinite(value) && value !== null ? part(value) : 0);
    this.amount.style.clipPath = this.vertical ? `inset(${rest}% 0 0 0)` : `inset(0 ${rest}% 0 0)`;
    this.mark.hidden = mark === null || !Number.isFinite(mark);
    this.mark.style.left = `${part(mark)}%`;
    this.value.textContent = text || "–";
  }
}

/** Color bars of the signal quality. The color at the top of the bar shows the condition. */
const NOISE_BAR = {
  name: "C/N", vertical: true, scale: [[0, 0], [60, 100]],
  colors: [[0, "critical"], [USABLE_NOISE - 4, "critical"], [USABLE_NOISE, "warning"], [GOOD_NOISE - 4, "warning"], [GOOD_NOISE, "good"]],
};
const LEVEL_BAR = { name: "dBµV", vertical: true, scale: [[0, 0], [110, 100]], colors: [] };
/** Minimum field strength in dBµV/m for stereo in ITU-R BS.412-9, Table 1, with the color from this value. */
const FIELD_LIMITS = [["rural", 54, "#30a0e8"], ["urban", 66, "#20b040"], ["large cities", 74, "#80ff80"]];
/** The colors for the input level, which depend on the difference between the field strength and this level. */
const levelColors = (difference) => FIELD_LIMITS.reduce(
  (colors, [, limit, color]) => [...colors, [limit - difference - 2, colors.at(-1)[1]], [limit - difference, color]], [[0, "#1020c0"]]);
/** The last part of the scale is only for the overload, because the peak cannot be higher than 0 dBFS. */
const CONVERTER_BAR = {
  name: "I/Q", vertical: true, scale: [[-48, 0], [-12, 50], [-3, 78], [OVERLOAD, 90], [0, 100]],
  colors: [[-48, "#1020c0"], [-15, "#2080c0"], [-12, "#20c040"], [-4, "#20c040"], [-3, "#d0e020"], [OVERLOAD, "#d0e020"], [OVERLOAD, "critical"]],
};

/** Level bars in dB. Low levels have less space. */
const AUDIO_LEVELS = {
  scale: [[-60, 0], [-30, 18], [-24, 25], [3, 100]],
  lines: [-60, -50, -40, -30, -24, -20, -16, -12, -8, -4, 0],
  withoutNumber: [-50, -30],
  colors: [[-60, "good"], [-12, "good"], [-12, "warning"], [-8, "warning"], [-8, "critical"]],
};

/** Marks at some levels, as children of a scale or a bar. */
const levelMarks = (bar, levels, className, text = () => "") => levels.map((db) => {
  const mark = element("span", { className, textContent: text(db) });
  mark.style.left = `${bar.position(db)}%`;
  return mark;
});

/** A horizontal bar with color zones. The part above the level is dark, and lines divide the bar. */
function levelBar(name) {
  const bar = new ColorBar({ name, ...AUDIO_LEVELS });
  bar.amount.after(...levelMarks(bar, AUDIO_LEVELS.lines, "line"));
  return bar;
}

/** The numbers and the marks above a bar, with a mark for each 1 dB in the wide part. */
function levelScale(bar) {
  const { lines, withoutNumber } = AUDIO_LEVELS;
  const small = [...steps(-55, -35, 10), ...steps(-23, 3, 1)].filter((db) => !lines.includes(db));
  return element("div", { className: "bar-scale" },
    ...levelMarks(bar, lines.filter((db) => !withoutNumber.includes(db)), "number", (db) => number(db, 0)), ...levelMarks(bar, lines, "tick large"), ...levelMarks(bar, small, "tick"));
}

/** All important data on one page without scrolling. */
function monitor() {
  let shown = {};
  const cell = (className, title = "") => element("div", { className: `cell ${className}`, title, textContent: "–" });
  const station = {
    frequency: cell("frequency", `Frequency in MHz. The color shows the C/N: green from ${GOOD_NOISE} dB, yellow from ${USABLE_NOISE} dB, red below`), ps: cell("ps", "Station name (PS)"), pi: cell("pi", "Program identification (PI)"),
    text: cell("text", "RadioText"), pty: cell("pty", "Program type (PTY)"), clock: cell("clock"),
    errors: cell("errors", "RDS blocks with errors"),
  };
  const flag = (name, title, read) => ({ node: element("div", { className: "cell flag", title, textContent: name }), read });
  const identification = (bit) => ({ rds: { data: d } }) => d.decoder_identification !== null && (d.decoder_identification >> bit) & 1;
  const flags = {
    tp: flag("TP", "Traffic program", (r) => r.rds.data.traffic_program),
    ta: flag("TA", "Traffic announcement", (r) => r.rds.data.traffic_announcement),
    ms: flag("MS", "Lit: music. Dark: speech", (r) => r.rds.data.music),
    st: flag("ST", "Stereo pilot", (r) => r.pilot.present),
    ah: flag("AH", "Artificial head", identification(1)),
    cmp: flag("CMP", "Compressed", identification(2)),
  };
  const bars = {
    noise: new ColorBar(NOISE_BAR),
    level: new ColorBar(LEVEL_BAR),
    converter: new ColorBar(CONVERTER_BAR),
  };
  bars.noise.node.title = "Carrier to noise ratio in 200 kHz (estimate) in dB. The colors are those of the frequency";
  bars.converter.node.title = "Peak at the converter in dBFS. Blue: too low. Green: from −12 dB. Yellow: less than 3 dB to the overload. Red: overload";

  const tile = (name, unit, className, title) => {
    const value = element("div", { className: "cell value", textContent: "–" });
    const note = element("small", { className: "note" });
    const node = element("div", { className: `reading ${className}`, title },
      element("div", { className: "cell name" }, name, element("small", { textContent: unit })), value, note);
    return { note, show(text, state = "") { value.textContent = text; node.dataset.state = state; } , node };
  };
  const tiles = {
    power: tile("Power", "dBr", "", "MPX power in 60 s"),
    modulation: tile("+ Mod −", unit().name, "wide", "Positive and negative peak deviation"),
    pilot: tile("Pilot", unit().name, "", "Deviation of the 19 kHz pilot"),
    rds: tile("RDS", unit().name, "", "Deviation of the RDS subcarrier"),
    channels: tile("De-mod", unit().name, "wide", "Peaks of the left and right channel without de-emphasis"),
  };
  const levels = ["left", "right"].map((key) => ({ key, bar: levelBar(key === "left" ? "L" : "R") }));
  const sound = {
    loudness: tile("LUFS-S", "", "", "Short-term loudness of EBU R 128: 3 s, without a gate"),
    psr: tile("PSR", "", "wide", "Peak to short-term loudness ratio in dB"),
    punch: tile("Punch", "dB", "", "P95 of the punch in the last 7 s. A value nearer to 0 dB is more punch. See the screen Audio"),
    speech: tile("Speech", "LUFS", "speech", ""),
    clarity: tile("Speech clarity", "%", "speech wide", ""),
  };
  const SPEECH_TITLES = {
    speech: "Loudness of the parts with speech in the last 10 s. Without speech, the number disappears",
    clarity: "Experimental: how clear the speech is above music and noise, as the mean value of the last 10 s. Without speech, the number disappears",
  };
  /** Shows the values of the speech. Without speech, the last number fades away. */
  const showSpeech = (speech) => {
    for (const [key, value] of [["speech", speech && number(speech.loudness)], ["clarity", speech && number(speech.clarity, 0)]]) {
      if (value) sound[key].show(value);
      sound[key].node.classList.toggle("silent", !value);
    }
    if (speech) sound.clarity.node.style.setProperty("--clarity", clarityColor(speech.clarity));
  };
  showSpeech(null);

  const margin = { left: 4, right: 32, top: 20, bottom: 4 };
  const decibels = () => ({ min: -90, max: 0, ticks: steps(-84, 0, 12), opposite: true });
  const rf = new Plot({
    x: { min: 0, max: 1, ticks: [], opposite: true, format: (mhz) => mhz.toFixed(Number.isInteger(Math.round(mhz * 100) / 10) ? 1 : 2) }, y: decibels(), unit: "dBFS", xUnit: "MHz", margin,
    onPick: (mhz) => rf.series.length && tune(Math.round(mhz * 10) / 10),
  });
  rf.canvas.title = "Click: tune to this frequency";
  const multiplex = new Plot({
    x: { min: 0, max: 63, opposite: true, format: (khz) => `${khz}${multiplex.plotWidth > 560 ? "k" : ""}` }, y: decibels(), unit: "dB", xUnit: "kHz", margin,
  });
  const loudnessGraph = new Plot({
    x: { min: -10, max: 0, opposite: true, format: (minutes) => new Date(Date.now() + minutes * 60e3).toTimeString().slice(0, 5) },
    y: { min: -12, max: -4, format: (lufs) => `${number(lufs, 0)} LUFS` }, unit: "LUFS", xUnit: "min", margin: { ...margin, left: 66, right: 4, bottom: 10 },
  });
  // The axis has the logarithm of the frequency.
  const log = Math.log2;
  const audioSpectrum = new Plot({
    x: {
      min: log(10), max: log(22e3), format: (x) => { const hz = Math.round(2 ** x); return hz < 1000 ? String(hz) : `${hz / 1000}k`; },
      ticks: [10, 20, 40, 80, 120, 200, 500, 1e3, 2e3, 5e3, 10e3, 20e3].map(log),
      grid: [10, 100, 1e3, 10e3].flatMap((decade) => steps(1, 9, 1).map((n) => n * decade)).filter((hz) => hz < 22e3).map(log),
      sections: AUDIO_PARTS.map(([name, end], n) => ({ name, start: log(AUDIO_PARTS[n - 1]?.[1] ?? 20), end: log(end) })),
    },
    y: { min: -60, max: -10, ticks: steps(-60, -10, 10) }, unit: "dB", xUnit: "Hz", margin: { left: 32, right: 8, top: 20, bottom: 20 },
  });
  let audioCurves = [];
  audioSpectrum.formatX = (x) => String(Math.round(2 ** x));
  const scopes = { [STREAMS.scope]: new Afterglow(), [STREAMS.quadrature]: new Afterglow() };
  /** Oscilloscope of each phosphor stream. */
  const screens = { [STREAMS.phosphor]: scopes[STREAMS.scope], [STREAMS.phosphor2]: scopes[STREAMS.quadrature] };
  for (const scope of Object.values(scopes)) scope.beam = new Phosphor();
  const traces = { rf: new Trace(), multiplex: new Trace() };
  const names = { spectrum: element("span"), scope: element("span", { className: "toolbar" }), quadrature: element("span"), audio: element("span") };
  const panel = (graph, position, title) => {
    graph.title = element("h2", { className: position }, title);
    return element("section", { className: "panel" }, graph.node, graph.title);
  };
  const full = button("⛶", () => (document.fullscreenElement ? document.exitFullscreen() : node.requestFullscreen()), "Full screen");
  full.className = "full-screen";
  full.ariaLabel = "Full screen";

  const node = element("div", { className: "monitor" },
    element("section", { className: "panel station" },
      element("div", { className: "bars" }, ...Object.values(bars).map((bar) => bar.node)),
      element("div", { className: "row" }, station.frequency, station.ps, station.pi, full),
      element("div", { className: "row" }, station.text),
      element("div", { className: "row" }, station.pty, flags.tp.node, flags.ta.node, flags.ms.node),
      element("div", { className: "row small" }, station.clock, flags.st.node, flags.ah.node, flags.cmp.node, station.errors)),
    element("section", { className: "panel numbers" },
      element("div", { className: "readings" }, ...Object.values(tiles).map((t) => t.node)),
      element("div", { className: "readings low" }, ...Object.values(sound).map((t) => t.node)),
      element("div", { className: "levels", title: "Audio after the de-emphasis. Bar: RMS level of 600 ms. Line: peak. 0 dB is 75 kHz (100%). Green to −12 dB, yellow to −8 dB, red above." },
        levelScale(levels[0].bar), ...levels.map(({ bar }) => bar.node))),
    panel(loudnessGraph, "bottom right", "Short-term loudness"),
    panel(rf, "bottom left", "RF spectrum"),
    panel(multiplex, "inside center", names.spectrum),
    panel(audioSpectrum, "inside axis", names.audio),
    panel(scopes[STREAMS.scope], "top left", names.scope),
    panel(scopes[STREAMS.quadrature], "top left", names.quadrature));

  const applyOptions = (options) => {
    for (const scope of Object.values(scopes)) {
      scope.beam.set(options);
      scope.phosphor = options.style === "phosphor" ? scope.beam : null;
      scope.fading = fadingOf(options.persistence);
      scope.draw();
    }
  };
  const clearScopes = () => {
    for (const scope of Object.values(scopes)) { scope.beam.clear(); scope.clear(); }
  };
  applyOptions(scopeOptions());
  return {
    get streams() {
      return ["rf", "spectrum", "audio", ...(scopeOptions().style === "phosphor" ? ["phosphor", "phosphor2"] : ["scope", "quadrature"])];
    },
    node,
    scopeOptions: applyOptions,
    clearScopes,
    state(state) {
      const { settings, view, session } = state;
      if (shown.session !== session) Object.values(traces).forEach((trace) => trace.reset());
      const khz = settings.deviation_bandwidth_khz;
      tiles.modulation.note.textContent = khz < FULL_BANDWIDTH_KHZ ? `up to ${khz} kHz` : "";
      station.frequency.textContent = number(settings.frequency_mhz, 2).replace(/0$/, "");
      const isOff = !settings.speech || Boolean(state.speech_error);
      for (const [key, title] of Object.entries(SPEECH_TITLES)) {
        sound[key].node.classList.toggle("off", isOff);
        sound[key].node.title = isOff ? state.speech_error ?? "The speech meter is off. Switch it on in Settings" : title;
      }
      // A change of the volume, for example, must not remove the curves.
      const isSame = shown.key === curvesKey(state);
      shown = { session, key: curvesKey(state) };
      if (isSame) return;
      multiplex.isMpx = view.spectrum_signal === "mpx";
      names.spectrum.replaceChildren(viewSelect("Spectrum", SIGNALS, view.spectrum_signal, (spectrum_signal) => { traces.multiplex.reset(); changeView({ spectrum_signal }); }));
      names.scope.replaceChildren(viewSelect("Oscilloscope", SIGNALS, view.scope_signal, (scope_signal) => changeView({ scope_signal })), scopeTime(view, ""), button("⚙", showScopeOptions, "Options of the oscilloscope display"));
      names.quadrature.replaceChildren(viewSelect("Oscilloscope 2", SIGNALS, view.second_scope_signal, (second_scope_signal) => changeView({ second_scope_signal })));
      audioCurves = AUDIO_CURVES[view.audio_channels];
      names.audio.replaceChildren(viewSelect("Audio", AUDIO_CHANNELS, view.audio_channels, (audio_channels) => changeView({ audio_channels })),
        legend(...audioCurves.map((name) => [name, curveColor(name)])));
      multiplex.x.ticks = multiplex.isMpx ? [3.5, 10, 16, 18, 20, 22, 38, 54, 57, 60] : undefined;
      for (const [stream, signal] of [["scope", view.scope_signal], ["quadrature", view.second_scope_signal]]) {
        const scope = scopes[STREAMS[stream]];
        scope.range = signal === "rds" ? unit().small : unit().large;
        scope.rangeKhz = (scope.range * unit().hertz) / 1e3;
        scope.beam.clear();
        scope.limits = signal === "rds" ? [] : deviationLimits();
        scope.clear();
      }
    },
    report(r) {
      const { deviation: dev, pilot, rds, power, stereo, input } = r;
      const { data: d } = rds;
      const known = r.carrier_offset !== null;
      station.ps.textContent = d.ps?.trim() || "–";
      station.pi.textContent = d.pi === null ? "–" : d.pi.toString(16).toUpperCase().padStart(4, "0");
      station.text.textContent = d.radio_text?.trim() || "–";
      station.pty.textContent = d.pty === null ? "–" : PROGRAM_TYPES[d.pty] || "No program type";
      station.clock.textContent = clockText(d.clock_time) ?? "–";
      station.clock.title = clockTitle(d.clock_time);
      station.errors.textContent = rds.block_error_rate === null ? "–" : `${number(100 * rds.block_error_rate)}%`;
      for (const { node: lamp, read } of Object.values(flags)) lamp.classList.toggle("on", Boolean(read(r)));

      station.frequency.dataset.state = noiseState(r.carrier_to_noise);
      bars.noise.show(r.carrier_to_noise, null, number(r.carrier_to_noise, 0));
      const level = input.level;
      bars.level.node.hidden = !level;
      if (level) {
        const difference = fieldStrength(0, app.state.settings.frequency_mhz, erpSettings().gain);
        bars.level.setColors(levelColors(difference));
        bars.level.show(level.dbuv, null, number(level.dbuv, 0));
        bars.level.node.title = `Input level in dBµV. The field strength is approximately ${number(level.dbuv + difference, 0)} dBµV/m with the antenna gain in the screen Condition. `
          + `Minimum for stereo in ITU-R BS.412: ${FIELD_LIMITS.map(([area, limit]) => `${limit} (${area})`).join(", ")}`;
      }
      bars.converter.node.hidden = !r.reflection;
      bars.converter.show(input.converter_peak_dbfs, null, number(input.converter_peak_dbfs, 0));

      const range = (value, min, max, uncertainty = LEVEL_UNCERTAINTY) => LIMIT_STATES[limitState(r, value, min, max, uncertainty)][0];
      const hasPower = power.sixty_seconds !== null && power.window_seconds >= 60;
      tiles.power.show(signed(power.sixty_seconds, 1), hasPower ? range(power.sixty_seconds, -Infinity, app.state.settings.power_limit_db, POWER_UNCERTAINTY) : "");
      tiles.modulation.show(known ? `${number(inUnit(dev.positive), 0)} ${number(inUnit(dev.negative), 0)}` : "–",
        known ? deviationState(Math.max(dev.positive, dev.negative), r) : "");
      tiles.pilot.show(pilot.present ? number(inUnit(pilot.deviation)) : "–", pilot.present ? range(pilot.deviation, 6e3, 7.5e3) : "");
      tiles.rds.show(rds.status === "none" ? "–" : number(inUnit(rds.deviation)), rds.status === "none" ? "" : range(rds.deviation, 1e3, 7.5e3));
      tiles.channels.show(["left", "right"].map((key) => number(inUnit(stereo[key].peak), 0)).join(" "));
      sound.loudness.show(number(r.loudness.short_term));
      sound.psr.show(number(r.loudness.psr), psrState(r.loudness.psr));
      sound.punch.show(number(r.punch?.p95 ?? null));
      showSpeech(r.speech);
      for (const { key, bar } of levels) bar.show(stereo[key].bar_db, stereo[key].peak_deemphasized_db);
    },
    history(points) {
      const minutes = -loudnessGraph.x.min;
      const values = points.slice(-60 * minutes).map((point) => point.loudness).filter((x) => x !== null && x > -40);
      if (values.length) {
        // The scale has steps of 1 LUFS if possible, and a range of 6 LUFS or more.
        const max = Math.ceil(Math.max(...values) + 0.5);
        const min = Math.min(max - 6, Math.floor(Math.min(...values) - 0.5));
        Object.assign(loudnessGraph.y, { min, max, ticks: max - min <= 10 ? steps(min, max, 1) : undefined });
      }
      const now = new Date();
      const passed = now.getSeconds() / 60 + now.getMilliseconds() / 60e3;
      loudnessGraph.x.ticks = steps(-passed - minutes + 1, 0, 1);
      showHistory(loudnessGraph, points, 60 * minutes, [["Short-term", "series-1", "loudness"]]);
    },
    frame(stream, values) {
      if (stream === STREAMS.rf) {
        const { start, step, first, second } = curves(values);
        const known = first.findIndex((db) => !Number.isNaN(db));
        const end = first.findLastIndex((db) => !Number.isNaN(db)) + 1;
        if (end <= known) return;
        traces.rf.add(first.slice(known, end), second.slice(known, end), 3);
        const center = app.state.settings.frequency_mhz;
        const [x0, dx] = [center + (start + known * step) / 1e6, step / 1e6];
        const x1 = x0 + (end - known) * dx;
        // Each field of the grid is one channel, and the tuned one is in the middle of its field.
        const first_channel = center - CHANNEL * Math.floor((center - x0) / CHANNEL);
        Object.assign(rf.x, { min: x0, max: x1, ticks: steps(first_channel, x1, CHANNEL), grid: steps(first_channel - CHANNEL / 2, x1, CHANNEL).filter((x) => x > x0) });
        rf.show([{ name: "Level", color: "series-1", x0, dx, y: traces.rf.decibels, fill: true, bright: [center - 0.1, center + 0.1], thin: true }]);
      } else if (stream === STREAMS.spectrum) {
        const { step, first, second } = curves(values);
        const count = multiplex.isMpx ? Math.ceil(63e3 / step) : first.length;
        multiplex.x.max = (count * step) / 1e3;
        traces.multiplex.add(first.slice(0, count), second.slice(0, count), 3);
        multiplex.show([{ name: "Level", color: "series-1", x0: 0, dx: step / 1e3, y: traces.multiplex.decibels, fill: true, thin: true }]);
      } else if (screens[stream]) {
        screens[stream].beam.add(values);
        screens[stream].draw();
      } else if (scopes[stream]) {
        const { low, high } = scopeCurves(values);
        scopes[stream].add(low, high);
      } else if (stream === STREAMS.audio) {
        const [start, points, count] = values;
        // After a change of the selection, one frame can have the old curves.
        if (count !== audioCurves.length) return;
        const [x0, dx, length] = [log(start), 1 / points, (values.length - 3) / count];
        const curve = (name, n) => {
          const levels = Array.from(values.subarray(3 + n * length, 3 + (n + 1) * length));
          // A band of a constant part of an octave already has a slope of 3 dB relative to the density.
          return { name, color: curveColor(name), x0, dx, y: levels.map((level, k) => level + (AUDIO_SLOPE - 3) * (x0 + k * dx - log(1e3))) };
        };
        audioSpectrum.show(audioCurves.map(curve).reverse());
      }
    },
  };
}

function spectrum() {
  const rf = new Plot({ x: { min: -600, max: 600, label: "Distance from the carrier (kHz)" }, y: { min: -100, max: 0, label: "Level (dBFS)" }, unit: "dB", xUnit: "kHz", markers: true });
  const mpx = new Plot({ x: { min: 0, max: 100, label: "Frequency (kHz)" }, y: { min: -100, max: 0, label: "Level (dB)" }, unit: "dB", xUnit: "kHz", markers: true });
  const waterfall = new Waterfall();
  const traces = { rf: new Trace(), mpx: new Trace() };
  const options = store.get("spectrum", { average: 10, hold: false });
  let reference = {};
  const bands = [{ x: 19, name: "Pilot" }, { x: 38, name: "38 kHz" }, { x: 57, name: "RDS" }];
  const reset = () => { traces.rf.reset(); traces.mpx.reset(); };
  const signalSelect = element("span");
  const change = (changes) => { Object.assign(options, changes); store.set("spectrum", options); reset(); };
  const show = (plot, trace, key, { start, step }) => {
    const curve = { x0: start / 1e3, dx: step / 1e3 };
    const series = [];
    if (reference[key]) series.push({ name: "Reference", color: "muted", ...reference[key], thin: true });
    if (options.hold) series.push({ name: "Highest", color: "series-2", ...curve, y: trace.highest, thin: true });
    series.push({ name: "Mean", color: "series-1", ...curve, y: trace.decibels });
    plot.show(series);
  };
  const referenceButton = button("Store reference", () => {
    const store = (trace, plot) => trace.mean && { x0: plot.series.at(-1).x0, dx: plot.series.at(-1).dx, y: trace.decibels };
    reference = Object.keys(reference).length ? {} : { rf: store(traces.rf, rf), mpx: store(traces.mpx, mpx) };
    referenceButton.textContent = Object.keys(reference).length ? "Remove reference" : "Store reference";
  }, "Keeps the current curves for a comparison");
  return {
    streams: ["rf", "spectrum"],
    node: element("div", { className: "screen fill-2" },
      element("div", { className: "toolbar" },
        select("Average", [[1, "Off"], [3, "3"], [10, "10"], [30, "30"], [100, "100"]], options.average, (average) => change({ average })),
        select("Highest values", [[false, "Off"], [true, "On"]], options.hold, (hold) => change({ hold })),
        button("Reset", reset), referenceButton),
      card(["RF spectrum ", element("small", { textContent: "resolution 1.1 kHz" })], rf.node),
      card("RF spectrum over time", waterfall.node),
      element("div", { className: "toolbar" }, signalSelect),
      card(["Spectrum of the signal ", element("small", { textContent: "0 dB is a sine wave with 75 kHz deviation" })], mpx.node)),
    state({ view }) {
      signalSelect.replaceChildren(viewSelect("Signal", SIGNALS, view.spectrum_signal, (spectrum_signal) => {
        reference.mpx = null;
        traces.mpx.reset();
        changeView({ spectrum_signal });
      }));
      mpx.lines = view.spectrum_signal === "mpx" ? bands : [];
    },
    frame(stream, values) {
      const frame = curves(values);
      if (stream === STREAMS.rf) {
        // The frame has the full range of the receiver. This screen shows only the station.
        const from = Math.round((rf.x.min * 1e3 - frame.start) / frame.step);
        const to = Math.round((rf.x.max * 1e3 - frame.start) / frame.step);
        const near = { ...frame, start: frame.start + from * frame.step, first: frame.first.slice(from, to), second: frame.second.slice(from, to) };
        traces.rf.add(near.first, near.second, options.average);
        show(rf, traces.rf, "rf", near);
        waterfall.add(near.first);
      } else if (stream === STREAMS.spectrum) {
        mpx.x.max = (frame.first.length * frame.step) / 1e3;
        traces.mpx.add(frame.first, frame.second, options.average);
        show(mpx, traces.mpx, "mpx", frame);
      }
    },
  };
}

function scope() {
  let shown = null;
  const plot = new Plot({ x: { min: 0, max: 5, label: "Time (ms)" }, y: deviationAxis(unit().large, -unit().large), unit: unit().name, xUnit: "ms", markers: true });
  const tools = element("div", { className: "toolbar" });
  const readout = element("span", { className: "readout" });
  let frozen = false;
  let envelope = null;
  let useEnvelope = false;
  const freeze = button("Freeze", () => {
    frozen = !frozen;
    freeze.textContent = frozen ? "Continue" : "Freeze";
  });
  const hold = button("Keep extremes", () => {
    useEnvelope = !useEnvelope;
    envelope = null;
    hold.textContent = useEnvelope ? "Do not keep extremes" : "Keep extremes";
  }, "Shows the lowest and highest value of each point");
  const beam = new Phosphor();
  const applyOptions = (options) => {
    const isPhosphor = options.style === "phosphor";
    beam.set(options);
    plot.phosphor = isPhosphor ? beam : null;
    hold.hidden = readout.hidden = isPhosphor;
    plot.show([]);
  };
  applyOptions(scopeOptions());
  return {
    get streams() { return [plot.phosphor ? "phosphor" : "scope"]; },
    scopeOptions: applyOptions,
    clearScopes() { envelope = null; beam.clear(); plot.draw(); },
    node: element("div", { className: "screen fill" }, tools, card("Oscilloscope", plot.node)),
    state(state) {
      const { view } = state;
      if (shown === curvesKey(state)) return;
      shown = curvesKey(state);
      envelope = null;
      const range = view.scope_signal === "rds" ? unit().small : unit().large;
      Object.assign(plot.y, { min: -range, max: range });
      plot.rangeKhz = (range * unit().hertz) / 1e3;
      beam.clear();
      plot.lines = view.scope_signal === "mpx" ? deviationLimits() : [];
      tools.replaceChildren(
        viewSelect("Signal", SIGNALS, view.scope_signal, (scope_signal) => changeView({ scope_signal })),
        scopeTime(view, "Time"),
        viewSelect("Trigger", [[null, "Off"], ...[0, 10, 30, 60].map((khz) => [khz, `${limitText(khz * 1e3)}, up`])], view.scope_trigger, (scope_trigger) => changeView({ scope_trigger })),
        freeze, hold, button("Display options", showScopeOptions), readout);
    },
    frame(stream, values) {
      if (frozen) return;
      if (stream === STREAMS.phosphor && plot.phosphor) {
        beam.add(values);
        plot.x.max = beam.step * beam.columns;
        plot.draw();
      }
      if (stream !== STREAMS.scope || plot.phosphor) return;
      const { step, count, low, high } = scopeCurves(values);
      const curve = { x0: 0, dx: step };
      plot.x.max = step * count;
      const series = [{ name: "Signal", color: "series-1", ...curve, low, high }];
      if (useEnvelope) {
        envelope = envelope?.low.length === count
          ? { low: envelope.low.map((v, n) => Math.min(v, low[n])), high: envelope.high.map((v, n) => Math.max(v, high[n])) }
          : { low, high };
        series.unshift({ name: "Highest", color: "series-2", ...curve, y: envelope.high, thin: true },
          { name: "Lowest", color: "series-2", ...curve, y: envelope.low, thin: true });
      }
      plot.show(series);
      const reading = (list, choose) => withUnit(list.reduce((a, b) => choose(a, b)) * unit().hertz);
      readout.textContent = `Lowest ${reading(low, Math.min)}, highest ${reading(high, Math.max)}`;
    },
  };
}

function mask() {
  const plot = new Plot({ x: { min: -170, max: 170, label: "Distance from the carrier (kHz)" }, y: { min: -60, max: 5, label: "Level (dB)" }, unit: "dB", xUnit: "kHz", markers: true });
  const half = [[74, 0], [107.5, -15], [124, -30], [152.5, -40]];
  plot.outline = [...half.map(([x, y]) => [-x, y]).reverse(), ...half];
  const status = element("div", { className: "status big" });
  const detail = element("p", { className: "muted" });
  return {
    streams: ["mask"],
    node: element("div", { className: "screen fill" },
      element("div", { className: "toolbar" }, status, detail,
        control(button("Reset", () => send({ command: "reset_mask" })))),
      card(["Spectrum mask of ITU-R SM.1268-5, Annex 1 ", element("small", { textContent: "resolution bandwidth 10 kHz" })],
        legend(["Highest", "series-2"], ["Mean", "series-1"], ["Mask", "muted"]), plot.node)),
    report({ mask: m, carrier_to_noise: noise, reflection }) {
      if (!reflection) {
        status.className = "status big";
        status.textContent = "This source has no RF signal";
        return;
      }
      const complete = m.seconds >= app.state.mask_seconds;
      const inside = m.margin >= 0;
      // The standard needs 50 dB, and the levels have an uncertainty of 2 dB.
      const isSure = complete && noise >= 50 && Math.abs(m.margin) >= 2 && reflection.suitable === true;
      status.className = `status big ${m.margin === null ? "" : isSure ? (inside ? "good" : "critical") : inside ? "" : "warning"}`;
      status.textContent = m.margin === null ? "The first sweep is not complete" : `${inside ? "Within the mask" : "Above the mask"}${isSure ? "" : " (not sure)"}`;
      detail.textContent = [
        m.margin !== null && `Smallest margin ${number(m.margin)} dB at ${signed(m.margin_offset / 1e3, 0)} kHz`,
        `Time ${duration(m.seconds)}${complete ? "" : " (the standard needs 5 minutes, three times)"}`,
        `C/N ${number(noise)} dB${noise >= 50 ? "" : " (the standard needs 50 dB, thus this result is only an indication)"}`,
        m.detector === "swept" ? "Swept analyzer" : "Real-time detector (stricter than the standard)",
      ].filter(Boolean).join(" · ");
    },
    frame(stream, values) {
      if (stream !== STREAMS.mask) return;
      const { start, step, first, second } = curves(values);
      const curve = { x0: start / 1e3, dx: step / 1e3 };
      plot.show([{ name: "Mean", color: "series-1", ...curve, y: second }, { name: "Highest", color: "series-2", ...curve, y: first }]);
    },
  };
}

function statistics() {
  let seconds = store.get("history", 300);
  const { name, large, small } = unit();
  const limit = { x: inUnit(FULL_DEVIATION), name: limitText(FULL_DEVIATION) };
  const deviation = new Plot({ x: minutesAxis(), y: deviationAxis(large), unit: name, xUnit: "min" });
  deviation.lines = [{ y: limit.x, name: limit.name }];
  const power = new Plot({ x: minutesAxis(), y: { min: -12, max: 12, label: "MPX power (dBr)" }, unit: "dBr", xUnit: "min" });
  const carriers = new Plot({ x: minutesAxis(), y: deviationAxis(small), unit: name, xUnit: "min" });
  const loudness = new Plot({ x: minutesAxis(), y: { min: -40, max: 0, label: "Loudness (LUFS)" }, unit: "LUFS", xUnit: "min" });
  const percent = (value) => (value >= 0.01 ? String(value) : value.toExponential(0));
  const exceedance = new Plot({ x: deviationAxis(large), y: { min: 1e-5, max: 100, log: true, label: "Samples above (%)", format: percent }, unit: "% of the samples", xUnit: name });
  exceedance.lines = [{ x: inUnit(SURE_EXCESS), name: limitText(SURE_EXCESS) }, { y: 1e-4, name: "0.0001%" }];
  const peaks = new Plot({ x: { min: 0, max: large, label: `Peak deviation in 50 ms (${name})` }, y: { min: 0, max: 10, label: "Blocks (%)" }, unit: "% of the blocks", xUnit: name });
  peaks.lines = [limit];
  const status = element("div", { className: "status big" });
  const detail = element("p", { className: "muted" });
  const graphs = [
    [deviation, [["Positive", "series-1", "positive", inUnit(1)], ["Negative", "series-2", "negative", inUnit(1)]]],
    [power, [["1 s", "series-2", "power"], ["60 s", "series-1", "power_60s"]]],
    [carriers, [["Pilot", "series-1", "pilot", inUnit(1)], ["RDS", "series-2", "rds", inUnit(1)]]],
    [loudness, [["Short-term", "series-1", "loudness"]]],
  ];
  const help = element("p", { className: "muted", textContent: "Each complete minute shows its range from the lowest to the highest value. A gap is a time without a signal or a measurement." });
  const loadHistory = () => { if (seconds > LONGEST_SHORT_HISTORY) loadLongHistory(); };
  loadHistory();
  const showAll = () => {
    const isLong = seconds > LONGEST_SHORT_HISTORY;
    help.hidden = !isLong;
    for (const [plot, entries] of graphs) {
      setTimeAxis(plot, seconds);
      if (isLong) showLongHistory(plot, seconds, entries);
      else showHistory(plot, app.history, seconds, entries);
    }
  };
  return {
    node: element("div", { className: "screen" },
      element("div", { className: "toolbar" }, status, detail,
        control(button("Reset", () => send({ command: "reset" }))),
        select("Time", historyTimes, seconds, (value) => { seconds = value; store.set("history", value); showAll(); loadHistory(); })),
      element("div", { className: "columns" },
        card(["Deviation of all samples ", element("small", { textContent: "ITU-R SM.1268-5" })], exceedance.node),
        card("Peak deviation, distribution", peaks.node)),
      card("Peak deviation", legend(["Positive", "series-1"], ["Negative", "series-2"]), help, deviation.node),
      element("div", { className: "columns" },
        card("MPX power", legend(["60 s", "series-1"], ["1 s", "series-2"]), power.node),
        card("Pilot and RDS", legend(["Pilot", "series-1"], ["RDS", "series-2"]), carriers.node),
        card("Short-term loudness", loudness.node))),
    state({ settings }) {
      power.lines = [{ y: settings.power_limit_db, name: powerLimitText(settings) }];
    },
    report(r) {
      const { statistics: s } = r;
      const { isClean, isComplete } = accuracy(r);
      const fraction = s.samples_above_limit / Math.max(1, s.samples);
      const complete = s.seconds >= 900;
      // Peaks from 73 to 77 kHz can be on each side of the limit.
      const isSure = isClean && isComplete && complete && s.maximum <= SURELY_BELOW;
      status.className = `status big ${!s.samples ? "" : fraction > 1e-6 ? (isClean ? "critical" : "warning") : isSure ? "good" : ""}`;
      status.textContent = !s.samples ? "The measurement starts…"
        : fraction > 1e-6 ? (isClean ? "Above the limit" : "Above the limit, but the reception is not sure")
          : isSure ? "Within the limit" : complete ? "No sure result: the limit is in the range of the uncertainty, or the reception is not good" : "Not above the limit until now";
      detail.textContent = `${(100 * fraction).toFixed(6)}% of the samples above ${limitText(SURE_EXCESS)} (limit 0.0001%) · `
        + `Highest peak ${withUnit(s.maximum)} · Time ${duration(s.seconds)}${complete ? "" : " (15 minutes are necessary)"}`;
      let above = 0;
      const share = [...s.sample_histogram].reverse().map((count) => (above += count)).reverse();
      exceedance.show([{ name: "Samples above", color: "series-1", x0: 0, dx: inUnit(500), y: share.map((n) => (n ? (100 * n) / s.samples : NaN)) }]);
      const blocks = s.peak_histogram.reduce((a, b) => a + b, 0) || 1;
      const part = s.peak_histogram.map((n) => (100 * n) / blocks);
      peaks.y.max = Math.max(5, Math.ceil(Math.max(...part) / 5) * 5);
      peaks.show([{ name: "Blocks", color: "series-1", columns: true, x0: 0, dx: inUnit(1e3), y: part, alarm: (x) => x > limit.x - inUnit(500) }]);
    },
    history: showAll,
    loadHistory,
  };
}

/** Form for sending the RDS data to an encoder. */
function uecpForm() {
  const input = (id, properties) => element("input", { id: `uecp-${id}`, ...properties });
  const integer = (id, max) => input(id, { type: "number", min: 0, max, step: 1, required: true });
  const on = input("on", { type: "checkbox" });
  const groups = input("groups", { type: "checkbox" });
  const frequencies = input("frequencies", { type: "checkbox" });
  const address = input("address", { placeholder: "192.168.1.20:4001", maxLength: 200 });
  const port = input("port", { type: "number", min: 1, max: 65535, step: 1, required: true });
  const repeat = input("repeat", { type: "number", min: 1, max: 600, step: "any", required: true });
  const [site, encoder, dataSet, service] = [["site", 1023], ["encoder", 63], ["data-set", 255], ["service", 255]].map(([id, max]) => integer(id, max));
  const connection = element("select", { id: "uecp-connection" }, ...[["tcp_client", "TCP: connect to an encoder"], ["tcp_server", "TCP: other programs connect to Desvio75"], ["udp", "UDP: send to an address"]]
    .map(([value, textContent]) => element("option", { value, textContent })));
  const addressRow = field("Address and port", address, "Of the encoder or the program that receives the data.");
  const portRow = field("Port", port, "Other programs connect to this TCP port. Everybody in your network can read the data. They are the same data that the station sends to all receivers.");
  const update = () => { addressRow.hidden = connection.value === "tcp_server"; portRow.hidden = !addressRow.hidden; };
  connection.onchange = update;
  const status = element("p", { className: "status" });
  const node = element("form", { className: "settings" },
    card(["Send the RDS data ", element("small", { textContent: "UECP (EBU SPB 490), for RDS encoders and other programs" })],
      field("Send", on, "Sends each change immediately. An encoder at a different transmitter can then send the same RDS data. The encoder must not be the one of the received station."),
      field("Connection", connection, "For an encoder with a serial port, use a TCP to serial converter."), addressRow, portRow,
      field("Also send all other groups", groups, "RadioText Plus, traffic data (TMC), other networks (EON) and applications. The group sequence of the encoder must contain these groups."),
      field("Also send the alternative frequencies (AF)", frequencies, "Replaces the list in the encoder. For a relay transmitter, keep this off, because its list needs its own frequency."),
      field("Repeat all data (s)", repeat, "Also without a change, thus an encoder gets the data again after a restart."),
      field("Site address", site, "0 is for all sites."), field("Encoder address", encoder, "0 is for all encoders."),
      field("Data set (DSN)", dataSet, "0 is the active data set of the encoder."), field("Program service (PSN)", service, "0 is the main service. Some encoders need 1."),
      status,
      element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" }))));
  node.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    send({ command: "uecp", settings: {
      is_on: on.checked, connection: connection.value, address: address.value.trim(), port: Number(port.value), site: Number(site.value), encoder: Number(encoder.value),
      data_set: Number(dataSet.value), service: Number(service.value), repeat: Number(repeat.value), other_groups: groups.checked, frequencies: frequencies.checked,
    } });
  };
  let last = "";
  return {
    node,
    state({ uecp: s }) {
      if (JSON.stringify(s) === last) return;
      last = JSON.stringify(s);
      [on.checked, groups.checked, frequencies.checked] = [s.is_on, s.other_groups, s.frequencies];
      Object.entries({ connection, address, port, repeat, site, encoder, service }).forEach(([key, control]) => { control.value = s[key]; });
      dataSet.value = s.data_set;
      update();
    },
    report({ uecp: s, rds: { synchronized } }) {
      const isOn = app.state.uecp.is_on;
      const isWaiting = !s.error && s.connections === 0;
      status.className = `status ${!isOn ? "" : s.error ? "critical" : isWaiting || !synchronized ? "warning" : "good"}`;
      status.textContent = !isOn ? "Off" : s.error ? `No connection: ${s.error}`
        : isWaiting ? "Waiting for a connection" : !synchronized ? "The station has no RDS data now"
          : `${s.connections === null ? "Sending" : `${s.connections} connected`}, ${s.frames} frames`;
    },
  };
}

function rds() {
  // The form has the address of the encoder, which only persons with all rights get.
  const uecp = app.canChange ? uecpForm() : null;
  const ps = element("p", { className: "big" });
  const text = element("p", { className: "big" });
  const flags = (r) => {
    const bits = r.rds.data.decoder_identification;
    if (bits === null) return "–";
    const names = ["Stereo", "Artificial head", "Compressed", "Dynamic PTY"].filter((_, n) => (bits >> n) & 1);
    return names.join(", ") || "Mono";
  };
  const data = (read) => (r) => read(r.rds.data);
  const hex = (value) => value.toString(16).toUpperCase().padStart(4, "0");
  const values = new Values([
    ["Program identification (PI)", data((d) => d.pi !== null && hex(d.pi)), true],
    ["Long station name", data((d) => d.long_ps), true],
    ["Program type (PTY)", data((d) => d.pty !== null && `${d.pty} ${PROGRAM_TYPES[d.pty]}`), true],
    ["Program type name", data((d) => d.ptyn), true],
    ["Traffic program / announcement", data((d) => `${yesNo(d.traffic_program)} / ${yesNo(d.traffic_announcement)}`), true],
    ["Decoder identification", flags, true],
    ["Alternative frequencies", data((d) => d.alternative_frequencies.map((f) => (f / 10).toFixed(1)).join(", ")), true],
    ["Extended country code", data((d) => d.ecc !== null && hex(d.ecc).slice(2)), true],
    ["Clock", data((d) => clockText(d.clock_time)), true, data((d) => clockTitle(d.clock_time))],
    ["Other networks", data((d) => Object.entries(d.other_networks).map(([pi, n]) => `${hex(Number(pi))} ${n.name}`).join(", ")), true],
    ["Applications", data((d) => Object.entries(d.applications).map(([group, id]) => `${group}: ${hex(id)}`).join(", ")), true],
    ["Traffic message channel", data((d) => yesNo(d.traffic_message_channel)), true],
  ]);
  const signal = new Values([
    ["Level", (r) => (r.rds.status === "none" ? "None" : deviationText(r.rds.deviation))],
    ["S/N", (r) => `${number(r.rds.snr_db)} dB`],
    ["Phase to the pilot", rdsPhaseText],
    ["Locked to the pilot", (r) => yesNo(r.rds.locked)],
    ["Block errors", (r) => r.rds.block_error_rate !== null && `${number(100 * r.rds.block_error_rate)}%`],
    ["Not corrected", (r) => r.rds.lost_block_rate !== null && `${number(100 * r.rds.lost_block_rate)}%`],
  ]);
  const plus = element("div");
  const history = element("ol");
  const groups = element("tbody");
  const raw = element("div", { className: "mono" });
  const status = element("div", { className: "status" });
  return {
    node: element("div", { className: "screen" },
      element("div", { className: "columns" },
        card("Station name (PS)", ps, status), card("RadioText", text, plus)),
      element("div", { className: "columns" },
        card("Signal", signal.node), card("Data", values.node), card("Group types", element("table", {}, groups))),
      element("div", { className: "columns" },
        card("Last RadioTexts", history), card("Last groups", raw)),
      ...(uecp ? [uecp.node] : [])),
    state: uecp?.state,
    report(r) {
      const d = r.rds.data;
      uecp?.report(r);
      status.className = `status ${r.rds.synchronized ? "good" : "warning"}`;
      status.textContent = r.rds.synchronized ? "Synchronized" : "Not synchronized";
      ps.textContent = d.ps ?? "–";
      text.textContent = d.radio_text ?? "–";
      plus.replaceChildren(...d.radio_text_plus.map((item) =>
        element("p", { textContent: `${RT_PLUS[item.content_type] ?? `Type ${item.content_type}`}: ${item.text}` })));
      history.replaceChildren(...d.radio_text_history.map((entry) => element("li", { textContent: entry })));
      raw.textContent = [...d.raw_groups].reverse().join("\n");
      const counts = Object.entries(d.group_counts);
      const sum = counts.reduce((total, [, count]) => total + count, 0) || 1;
      groups.replaceChildren(...counts.map(([name, count]) => element("tr", {},
        element("th", { textContent: name }), element("td", { textContent: String(count) }),
        element("td", { textContent: `${number((100 * count) / sum)}%` }))));
      values.show(r);
      signal.show(r);
    },
  };
}

function audio() {
  const vector = new VectorScope();
  const tile = (name) => {
    const value = element("div", { className: "value", textContent: "–" });
    return { value, node: element("div", { className: "tile" }, element("div", { className: "muted", textContent: name }), value) };
  };
  const tiles = { momentary: tile("LUFS-M (0.4 s)"), short_term: tile("LUFS-S (3 s)"), long_term: tile("LUFS-L (10 s)"), integrated: tile("LUFS-I (all)"), psr: tile("PSR (dB)") };
  const punch = { p95: tile("P95 (dB)"), p95m: tile("P95M (%)"), mean: tile("Mean (dB)") };
  const group = (items) => element("div", { className: "tiles" }, ...Object.values(items).map((t) => t.node));
  const meters = ["left", "right"].map((key) => ({
    key,
    meter: new Meter({ name: key === "left" ? "Left, peak" : "Right, peak", unit: unit().name, min: 0, max: unit().large, limit: inUnit(FULL_DEVIATION) }),
  }));
  const output = new Meter({ name: "Audio output, peak at the highest volume", unit: "dBFS", min: -40, max: 10, limit: 0 });
  const fit = () => {
    const { positive, negative } = app.report.deviation;
    changeAudio({ full_scale_khz: Math.min(300, Math.ceil(Math.max(positive, negative, app.report.deviation.hold) / 5e3) * 5) });
  };
  const correlation = new Meter({ name: "Correlation of L and R", unit: "", min: -1, max: 1, zones: [[0, 1]], needle: true, decimals: 2, scale: "+1 is mono, below 0 is a phase error" });
  const plot = new Plot({ x: minutesAxis(), y: { min: -50, max: 0, label: "Loudness (LUFS)" }, unit: "LUFS", xUnit: "min" });
  return {
    streams: ["vector"],
    node: element("div", { className: "screen" },
      element("div", { className: "toolbar" },
        control(button("Reset", () => send({ command: "reset" }), "Starts LUFS-L, LUFS-I, the punch, the held peak of the PSR and all statistics again")),
        select("Vector gain", [[1, "× 1"], [2, "× 2"], [5, "× 5"], [10, "× 10"]], 1, (gain) => { vector.gain = gain; }),
        element("span", { className: "muted", textContent: "0 LUFS refers to 75 kHz deviation after the de-emphasis" })),
      element("div", { className: "columns" },
        element("div", { className: "screen" },
          card(["Loudness in LUFS, and PSR ", element("small", { textContent: "EBU R 128, AES e-Brief 373" })],
            group(tiles),
            element("p", { className: "muted", textContent: "LUFS-L and LUFS-I: mean value of 10 s and since the last reset, without the quiet parts. PSR: sample peak (decay 0.5 dB/s) minus the short-term loudness. A low value shows strong compression." }),
            element("h3", {}, "Punch ", element("small", { textContent: "experimental, Fenton and Lee" })),
            group(punch),
            element("p", { className: "muted", textContent: "Strength of the beats in the last 7 s, calculated for a loudness (LUFS-L) of −23 LUFS. P95: the highest 5% of the scores are above this value. P95M: P95 in percent of the mean value. More punch gives a higher P95 (nearer to 0 dB) and a lower P95M." })),
          card(["Levels ", element("small", { textContent: "deviation, before the de-emphasis" })],
            element("p", { className: "muted", textContent: "Deviation that each channel causes: highest peak and RMS of the last second. This is not the level of the audio that a listener hears. For that level, see De-mod in the screen Monitor." }),
            ...meters.map(({ meter }) => meter.node), correlation.node),
          card("Audio output", output.node, element("div", { className: "actions" },
            control(button("Set 0 dB to the highest deviation", () => app.report && fit(), "Uses the highest deviation since the last reset"))))),
        card("Stereo image", vector.node)),
      card("Short-term loudness", plot.node)),
    report({ loudness, stereo, punch: scores }) {
      for (const [key, { value }] of Object.entries(tiles)) value.textContent = number(loudness[key]);
      for (const [key, { value }] of Object.entries(punch)) value.textContent = number(scores?.[key] ?? null);
      tiles.psr.node.dataset.state = psrState(loudness.psr);
      for (const { key, meter } of meters) meter.show(inUnit(stereo[key].peak), ["", `RMS ${number(stereo[key].rms_db)} dB`]);
      const levels = app.audio.filter(Boolean).map((audio) => audio.peak_db);
      const peak = levels.length ? Math.max(...levels) : null;
      output.scale.textContent = `0 dBFS = ${app.state.settings.audio.full_scale_khz} kHz`;
      output.show(peak, within(peak <= 0, "Correct", "Too high for the output"));
      correlation.show(stereo.correlation, within(stereo.correlation > -0.1, "Correct", "Phase error"));
    },
    history(points) {
      showHistory(plot, points, 300, [["Short-term", "series-1", "loudness"]]);
    },
    frame(stream, values) {
      if (stream === STREAMS.vector) vector.show(values.slice());
    },
  };
}

function receiver() {
  const converter = new Meter({ name: "Converter peak", unit: "dBFS", min: -48, max: 0, zones: [[-12, -2]], decimals: 1, scale: "Best: −12 to −2 dBFS" });
  const depth = new Meter({ name: "AM depth", unit: "%", min: 0, max: 20, zones: [[0, 5]], decimals: 1, scale: "Below 5% is always suitable" });
  const gradient = new Meter({ name: "Reflection gradient", unit: "%/kHz", min: 0, max: 1, zones: [[0, 0.4]], decimals: 3, scale: "Limit 0.4 %/kHz" });
  const status = element("div", { className: "status big" });
  const reflection = (read) => (r) => r.reflection && read(r.reflection);
  const input = new Values([
    ["Level", (r) => (r.input.level ? `${number(r.input.level.dbuv)} dBµV (${number(r.input.level.dbm)} dBm)` : "Not calibrated")],
    ["Reading", reflection((x) => `${number(x.level_dbfs)} dBFS`)],
    ["Gain", (r) => r.input.gain !== null && `${number(r.input.gain)} dB`],
    ["C/N in 200 kHz (estimate)", (r) => `${number(r.carrier_to_noise)} dB`],
    ["Samples at the converter limit", (r) => `${number(r.input.clipped_percent, 4)}%`],
    ["Lost signal", (r) => `${number(r.input.lost_seconds, 2)} s`],
    ["Carrier offset", (r) => `${signed(r.carrier_offset, 1)} Hz`],
  ]);
  const channel = new Values([
    ["Channel response", reflection((x) => `${number(x.channel_response)}%`)],
    ["Echo amplitude × delay", reflection((x) => `${number(x.echo_product)} %·µs (limit 64)`)],
    ["Used frequency range", reflection((x) => x.range && `${number(x.range[0] / 1e3, 0)} to ${number(x.range[1] / 1e3, 0)} kHz`)],
    ["AM noise (75 µs)", reflection((x) => `${number(x.am_noise_db)} dB`)],
    ["Synchronous AM", reflection((x) => `${number(x.synchronous_am_db)} dB`)],
  ]);
  const kernels = element("tbody");
  const copy = button("Copy all results", async () => {
    if (!app.report) return;
    await navigator.clipboard.writeText(JSON.stringify(app.report, null, 2));
    copy.textContent = "Copied";
    setTimeout(() => { copy.textContent = "Copy all results"; }, 1500);
  }, "Puts all results into the clipboard as JSON text");
  return {
    node: element("div", { className: "screen" },
      element("div", { className: "toolbar" }, copy),
      element("div", { className: "columns" },
        card("Input", converter.node, input.node),
        card(["Measurement location ", element("small", { textContent: "ITU-R SM.1268-5" })], status, depth.node, gradient.node, channel.node),
        card(["Processor ", element("small", { textContent: "fastest instruction set of each function" })], element("table", {}, kernels)))),
    state({ simd }) {
      kernels.replaceChildren(...simd.map(([name, level]) => element("tr", {},
        element("th", { textContent: name }), element("td", { textContent: level }))));
    },
    report(r) {
      input.show(r);
      channel.show(r);
      const x = r.reflection;
      const peak = r.input.converter_peak_dbfs;
      converter.show(x ? peak : null, peak > OVERLOAD ? ["critical", "Too high"] : within(peak >= -12, "Good", "Low"));
      depth.show(x?.am_depth, within(x?.am_depth < 5, "Good", "High"));
      gradient.show(x?.gradient, within(x?.gradient <= 0.4, "Good", "High"));
      status.className = `status big ${!x || x.suitable === null ? "" : x.suitable ? "good" : "critical"}`;
      status.textContent = !x ? "This source has no RF signal" : !x.carrier_present ? "There is no FM carrier"
        : x.suitable === null ? "The result needs 10 s" : x.suitable ? "Suitable" : "Not suitable";
    },
  };
}

/** Tests of the dongle, its USB connection and its signal. */
function dongle() {
  const MIN_REJECTION = 30;
  /** The noise of the measurement hides smaller images. */
  const MAX_REJECTION = 50;
  const delays = new Plot({ x: { min: -10, max: 0, label: "Time (s)" }, y: { min: -5, max: 5, label: "Delay (ms)" }, unit: "ms", xUnit: "s" });
  const histogram = new Plot({ x: { min: 0, max: 255, label: "Value of the converter", ticks: [0, 32, 64, 96, 128, 160, 192, 224, 255] }, y: { min: 0, max: 1, label: "Samples (%)" }, unit: "%" });
  const gains = new Plot({ x: { min: 0, max: 50, label: "Gain (dB)" }, y: { min: -90, max: 0, label: "Level (dBFS)" }, unit: "dBFS", xUnit: "dB" });
  const iq = new IqScope();

  const start = (test) => () => send({ command: "test_receiver", test });
  const connectionButton = button("Test the connection (10 s)", start("connection"));
  const gainButton = button("Test all gains (5 s)", start("gains"));
  const offsetButton = button("Find the best frequency offset (1 min)", start("offsets"));
  const cancel = button("Cancel", () => send({ command: "cancel_test" }));
  const progress = element("span", { className: "readout" });
  const reset = button("Start again", () => send({ command: "reset_link" }), "Starts the measurement of the connection again");
  const useGain = button("Use this gain", () => changeSettings({ gain: app.state.tests.gains.best }));
  const gainText = element("p", { className: "muted" });
  const connectionText = element("p", { className: "muted" });

  const percent = (part, all) => (100 * part) / all;
  const link = (read) => (r) => r.receiver?.link && read(r.receiver.link);
  const signal = (read) => (r) => r.receiver && read(r.receiver);
  /** Each check gives the state and the result, or null without a result. */
  const checks = [
    ["Lost samples", "Each lost sample disturbs all measurements. Use a different USB connector or cable, or connect the dongle without a USB hub.", link((x) => {
      const test = app.state.tests.connection;
      const lost = x.lost_blocks > 0 || (test && (test.errors > 0 || test.lost_seconds > 0));
      return [lost ? "critical" : test ? "good" : "", lost ? "Samples were lost" : test ? "None, also in the connection test" : "None found. Do the connection test to be sure"];
    })],
    ["USB delay", "The driver can wait for approximately 0.2 s. After a longer delay, samples are lost. A different program or a power saving mode can cause delays.", link((x) => {
      const part = percent(x.largest_delay_ms, x.permitted_delay_ms);
      return [part < 50 ? "good" : part < 100 ? "warning" : "critical", `Longest ${number(x.largest_delay_ms)} ms`];
    })],
    ["Processor", "Time for the calculations. Above 100%, the computer is too slow and samples are lost.", signal((x) =>
      [x.load_percent < 60 ? "good" : x.load_percent < 90 ? "warning" : "critical", `${number(x.load_percent, 0)}% of the available time`])],
    ["Sample clock", "Compared with the clock of your computer, which can also have an error. The value must agree with the clock error in Calibration.", link((x) => {
      if (x.clock_ppm === null) return null;
      const difference = Math.abs(x.clock_ppm - (app.state.profile?.ppm ?? 0));
      return [difference < 20 ? "good" : "warning", `${signed(x.clock_ppm, 1)} ppm (± ${number(x.clock_uncertainty_ppm)})`];
    })],
    ["Converter level", "Best: peak from −12 to −2 dBFS. A level that is too high makes distortion, and a level that is too low adds noise.", signal(({ converter: x }) =>
      [x.clipped_percent > 0 ? "critical" : x.peak_dbfs >= -12 && x.peak_dbfs <= -2 ? "good" : "warning", `Peak ${number(x.peak_dbfs)} dBFS, ${number(x.used_bits)} of 8 bits`])],
    ["Converter values", "A value that never occurs shows a defective converter or errors in the data.", signal(({ converter: x }) =>
      [x.missing_values ? "critical" : "good", x.missing_values ? `${x.missing_values} values are missing` : "All values occur"])],
    ["I/Q balance", "If I and Q are not equal, each station has an image on the other side of the center.", signal(({ iq: x }) =>
      [x.image_rejection_db >= MIN_REJECTION ? "good" : "warning", `Images ${x.image_rejection_db > MAX_REJECTION ? `more than ${MAX_REJECTION}` : number(x.image_rejection_db, 0)} dB below the stations`])],
    ["Carrier to noise", "Below 40 dB, the noise increases the peak deviation. Below 20 dB, do not use the measurements.", (r) =>
      r.receiver && r.carrier_to_noise !== null && [noiseState(r.carrier_to_noise), `${number(r.carrier_to_noise)} dB`]],
  ];
  const rows = checks.map(([name, help, read]) => {
    const status = element("td", { className: "status", textContent: "–" });
    return { read, status, node: element("tr", {}, element("th", { textContent: name }), status, element("td", { className: "muted text", textContent: help })) };
  });

  const connection = new Values([
    ["Time of this measurement", link((x) => duration(x.seconds))],
    ["Lost blocks", link((x) => String(x.lost_blocks))],
    ["Irregularity of the arrival times", link((x) => `${number(x.jitter_ms, 2)} ms`)],
    ["Longest delay", link((x) => `${number(x.largest_delay_ms)} ms of ${number(x.permitted_delay_ms, 0)} ms`)],
    ["Most blocks that waited for the program", link((x) => `${x.most_waiting} of ${x.space}`)],
  ]);
  const converter = new Values([
    ["Peak", signal(({ converter: x }) => `${number(x.peak_dbfs)} dBFS`)],
    ["Samples at the limit", signal(({ converter: x }) => `${number(x.clipped_percent, 4)}%`)],
  ]);
  const balance = new Values([
    ["DC error of I and Q", signal(({ iq: x }) => `${x.dc_percent.map((dc) => `${signed(dc, 2)}%`).join(", ")}`)],
    ["DC level", signal(({ iq: x }) => `${number(x.dc_dbfs)} dBFS`)],
    ["Level of I relative to Q", signal(({ iq: x }) => `${signed(x.gain_error_db, 3)} dB`)],
    ["Phase error", signal(({ iq: x }) => `${signed(x.phase_error, 2)}°`)],
  ]);
  const channel = new Values([
    ["Station in 200 kHz", signal(({ channel: x }) => `${number(x.level_dbfs)} dBFS`)],
    ["Lowest noise in 200 kHz", signal(({ channel: x }) => `${number(x.noise_dbfs)} dBFS`)],
    ["Occupied bandwidth (99%)", signal(({ channel: x }) => `${number(x.occupied_bandwidth / 1e3, 0)} kHz`)],
    ...[-400, -200, 200, 400].map((khz, n) => [`Channel at ${signed(khz, 0)} kHz`, signal(({ channel: x }) => x.adjacent_db[n] !== null && `${signed(x.adjacent_db[n], 1)} dB`)]),
  ]);

  const gainCard = card("Gain and noise", legend(["Station", "series-1"], ["Noise", "series-2"]), gains.node, gainText, element("div", { className: "actions" }, useGain));
  gainCard.classList.add("wide");

  const useOffset = button("Use the best offset", () => changeSettings({ offset_khz: app.state.tests.offsets.best_khz }));
  const offsetText = element("p", { className: "muted" });
  const offsetRows = element("tbody");
  const offsetTable = element("div", { className: "wide-table" }, element("table", { className: "list" },
    element("thead", {}, element("tr", {}, ...["Offset", "C/N", "AM noise", "RDS errors", "Gain", ""].map((name) => element("th", { textContent: name })))), offsetRows));
  const offsetCard = card(["Frequency offset ", element("small", { textContent: "of the active station" })], offsetText, offsetTable, element("div", { className: "actions" }, useOffset));
  offsetCard.classList.add("wide");
  let lastOffsets = "";

  function showOffsets(o, isActive) {
    // The user can click a button in the table, thus it changes only with new data.
    const active = app.state.settings.offset_khz;
    const data = JSON.stringify([o, active, isActive]);
    if (data === lastOffsets) return;
    lastOffsets = data;
    const khz = (value) => `${signed(value, 0)} kHz`;
    offsetTable.hidden = !o?.points.length;
    useOffset.hidden = !o?.is_complete || o.best_khz === null || o.best_khz === active || (o.current_is_good && o.current_khz === active);
    offsetText.textContent = !o ? "The interference is different at each position in the receiver range. This test measures the station two times at each offset, and finds the best one."
      : !o.is_complete ? (isActive ? "The test is active." : "The test is not complete.")
        : o.best_khz === null ? "There is no station that the program can measure without an overload."
          : o.current_is_good ? `Your offset of ${khz(o.current_khz)} is good. No other value is better by an important difference.${Math.abs(o.current_khz) > 450 && Math.abs(o.best_khz) <= 450 ? ` For the full emission check in an ANATEL report, use ${khz(o.best_khz)}, which is also good.` : ""}`
            : `Best offset: ${khz(o.best_khz)}. Your offset was ${khz(o.current_khz)}.`;
    offsetRows.replaceChildren(...(o?.points ?? []).map((p) => element("tr", {},
      element("td", {}, element(p.offset_khz === active ? "strong" : "span", { textContent: khz(p.offset_khz) + (p.offset_khz === active ? " (active)" : "") })),
      element("td", { className: p.carrier_to_noise === null ? "" : `status ${noiseState(p.carrier_to_noise)}`, textContent: p.carrier_to_noise === null ? "No station" : `${number(p.carrier_to_noise)} dB` }),
      element("td", { textContent: p.am_noise_db === null ? "–" : `${number(p.am_noise_db)} dB` }),
      element("td", { textContent: p.rds_errors === null ? "–" : `${number(100 * p.rds_errors)}%` }),
      element("td", { textContent: `${number(p.gain)} dB${p.is_overloaded ? ", overload" : ""}` }),
      element("td", {}, ...(isActive || p.offset_khz === active ? [] : [button("Use", () => changeSettings({ offset_khz: p.offset_khz }))])))));
  }

  function showTests({ tests, test_progress: part, running }) {
    showOffsets(tests.offsets, part !== null);
    const isActive = part !== null;
    connectionButton.disabled = gainButton.disabled = offsetButton.disabled = isActive || !running;
    cancel.hidden = !isActive;
    progress.textContent = isActive ? `Test: ${number(100 * part, 0)}%. The measurements are interrupted.` : "The tests interrupt the measurements.";
    const { connection: c, gains: g } = tests;
    connectionText.textContent = !c ? "In the connection test, the dongle sends a counter instead of the signal. Thus the program finds each lost sample."
      : `Connection test of ${number(c.seconds, 0)} s: ${c.errors} errors in the counter, ${number(c.lost_seconds, 2)} s lost by the program.`;
    useGain.hidden = !g?.best;
    gainText.textContent = !g ? "This test measures the station and the noise with each gain, and finds the best one."
      : [g.best === null ? "All gains are too high for the converter. Use an attenuator." : `Best gain: ${number(g.best)} dB. A higher gain does not make the reception better, or is too high for the converter.`,
        g.noise_limit !== null && `From ${number(g.noise_limit)} dB, the noise from the antenna and the tuner is stronger than that of the converter.`].filter(Boolean).join(" ");
    const series = (name, tone, read) => ({ name, color: tone, xs: g.points.map((p) => p.gain), dx: 1, y: g.points.map(read) });
    if (g) {
      gains.show([series("Noise", "series-2", (p) => p.noise_dbfs), series("Station", "series-1", (p) => p.level_dbfs)],
        { lines: g.best === null ? [] : [{ x: g.best, name: "Best" }] });
    }
  }

  return {
    streams: ["receiver"],
    node: element("div", { className: "screen" },
      element("div", { className: "toolbar" }, connectionButton, gainButton, offsetButton, cancel, progress),
      card("Results", element("table", { className: "checks" }, element("tbody", {}, ...rows.map((row) => row.node)))),
      element("div", { className: "columns diagrams" },
        card("USB connection", delays.node, connection.node, connectionText, element("div", { className: "actions" }, reset)),
        card("Converter", histogram.node, converter.node),
        card("I/Q diagram", iq.node, balance.node),
        gainCard,
        offsetCard,
        card("Signal", channel.node))),
    state: showTests,
    report(r) {
      for (const { read, status } of rows) {
        const [state, text] = read(r) || ["", r.receiver?.link === null ? "Only with a dongle" : "The measurement starts…"];
        status.className = `status ${state}`;
        status.textContent = text;
      }
      for (const values of [connection, converter, balance, channel]) values.show(r);
    },
    frame(stream, values) {
      if (stream !== STREAMS.receiver) return;
      const [counts, count] = [Array.from(values.subarray(0, 256), (x) => 100 * x), values[256]];
      histogram.y.max = Math.max(...counts) * 1.1;
      histogram.show([{ name: "Samples", color: "series-1", x0: 0, dx: 1, y: counts, fill: true, thin: true }]);
      const times = Array.from(values.subarray(257, 257 + count));
      if (count) {
        const range = Math.max(5, ...times.map(Math.abs)) * 1.1;
        Object.assign(delays.y, { min: -range, max: range });
        const dx = BLOCK_SECONDS;
        delays.show([{ name: "Delay", color: "series-1", x0: -dx * (count - 1), dx, y: times, thin: true }]);
      }
      iq.show(values.slice(257 + count));
    },
  };
}

/** Field of a form with an optional explanation. */
/** `name` is a text or a list of texts and nodes. */
const field = (name, input, help) => element("div", { className: "field" },
  element("label", { htmlFor: input.id }, ...[name].flat()), input, ...(help ? [element("small", { textContent: help })] : []));

const numberInput = (id, value, onchange) => element("input", { id, type: "number", step: "any", value: value ?? "", onchange });

/** Clock and level calibration of the active receiver. */
function calibration() {
  const ppm = numberInput("clock-ppm");
  const profileName = element("small");
  const estimate = element("strong", { textContent: "–" });
  let measured = null;
  const setClock = (value) => send({ command: "clock_error", ppm: value });
  const use = button("Use this value", () => measured !== null && setClock(Number(measured.toFixed(2))));
  const clockForm = element("form", {},
    field("Clock error (ppm)", ppm, "Type a known error. A negative value is a clock that is too slow: stations appear at a frequency that is too high. Empty: no correction."),
    element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" })));
  clockForm.onsubmit = (event) => {
    event.preventDefault();
    setClock(ppm.value === "" ? null : Number(ppm.value));
  };

  const findClock = button("Find the clock error (2 min)", () => send({ command: "test_receiver", test: "clock" }));
  const cancelClock = button("Cancel", () => send({ command: "cancel_test" }));
  const useClock = button("Use this value", () => setClock(Number(app.state.tests.clock.clock_ppm.toFixed(2))));
  useClock.className = "primary";
  const clockStatus = element("div", { className: "status big" });
  const clockText = element("p", { className: "muted" });
  const clockRows = element("tbody");
  const clockTable = element("div", { className: "wide-table" }, element("table", { className: "list" },
    element("thead", {}, element("tr", {}, ...["Network", "Frequency", "Clock error", ""].map((name) => element("th", { textContent: name })))), clockRows));

  /** Search for base stations. Only a sure result has a button to use it. */
  function showClock({ tests, test_progress: part, running, profile }) {
    const { clock: c } = tests;
    const isActive = part !== null;
    const isComplete = Boolean(c?.is_complete);
    findClock.disabled = isActive || !running;
    cancelClock.hidden = !isActive;
    useClock.hidden = isActive || !isComplete || !c.is_sure || Math.abs((profile?.ppm ?? 0) - c.clock_ppm) < 0.005;
    clockTable.hidden = !c?.stations.length;
    clockStatus.hidden = !c;
    clockStatus.className = `status big ${!isComplete ? "" : c.is_sure ? "good" : "warning"}`;
    clockStatus.textContent = !isComplete ? (isActive ? `The program looks for base stations: ${number(100 * part, 0)}%` : "The search is not complete")
      : c.clock_ppm === null ? "No base station found"
        : c.is_sure ? `Clock error ${signed(c.clock_ppm, 2)} ppm (± ${number(c.uncertainty_ppm, 2)} ppm)` : `Not sure: ${signed(c.clock_ppm, 2)} ppm`;
    clockText.textContent = !isComplete ? "The program receives GSM and LTE base stations from 717 to 960 MHz. Their frequency is much more accurate than the clock of the dongle. Let the dongle become warm for 10 minutes first. The FM measurements are interrupted."
      : c.clock_ppm === null ? "Use an antenna for 700 to 960 MHz, for example the small one of the dongle near a window. A filter for the FM band blocks these signals."
        : c.is_sure ? "Two or more base stations agree. The clock changes with the temperature, thus do this again if the temperature changes."
          : "Two or more base stations must agree. Try a different antenna or place.";
    clockRows.replaceChildren(...(c?.stations ?? []).map((s) => element("tr", {}, ...[
      s.network, `${number(s.frequency_mhz)} MHz`, `${signed(s.clock_ppm, 3)} ppm`, s.agrees ? "Agrees" : "Different, not used",
    ].map((textContent) => element("td", { textContent })))));
  }

  const inputs = {
    loss_db: numberInput("plan-loss", 10), uncertainty_db: numberInput("plan-uncertainty", 2),
    start_dbm: numberInput("plan-start", -50), lowest_dbm: numberInput("plan-lowest", -76), highest_dbm: numberInput("plan-highest", -6),
  };
  const planForm = element("form", {},
    element("p", { textContent: "Connect: signal generator, attenuator (10 to 30 dB), cable, dongle. Let the generator and the dongle become warm for 10 minutes. Set a sine wave without modulation. The default values are for the low output of a tinySA Basic. Do not connect more than +10 dBm to the dongle." }),
    field("Loss of attenuator and cable (dB)", inputs.loss_db, "Use the exact value, for example measured with a NanoVNA at 98 MHz. Each error of it goes into the result."),
    field("Uncertainty of the generator (dB)", inputs.uncertainty_db),
    field("First level (dBm)", inputs.start_dbm),
    field("Lowest level (dBm)", inputs.lowest_dbm),
    field("Highest level (dBm)", inputs.highest_dbm),
    element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Start the level calibration" }),
      button("Start with the tinySA", () => startCalibration(true), "The program sets the frequency and the level of a tinySA Basic. Connect its USB cable to the computer of the program")));
  const startCalibration = (with_tinysa) => {
    const plan = Object.fromEntries(Object.entries(inputs).filter(([, input]) => input.value !== "").map(([key, input]) => [key, Number(input.value)]));
    send({ command: "calibrate_level", plan, with_tinysa });
  };
  planForm.onsubmit = (event) => {
    event.preventDefault();
    startCalibration(false);
  };

  const instruction = element("p", { className: "big" });
  const level = numberInput("generator-level");
  const measure = button("Measure", () => {
    if (level.value !== "") send({ command: "generator_ready", level_dbm: Number(level.value) });
  });
  measure.className = "primary";
  const progress = element("p", { className: "muted" });
  const readings = element("tbody");
  const levelField = field("Level of the generator (dBm)", level, "Change this value if you set a different level.");
  const steps = element("div", {}, instruction, levelField,
    element("div", { className: "actions" }, measure, button("Cancel", () => send({ command: "cancel_calibration" }))),
    progress, element("table", { className: "numbers" }, readings));
  const stored = element("div");
  const row = (tag, ...cells) => element("tr", {}, ...cells.map((textContent) => element(tag, { textContent })));

  function showSteps(c) {
    planForm.hidden = Boolean(c);
    steps.hidden = !c;
    if (!c) return;
    const isPartOne = c.part === "gains";
    levelField.hidden = measure.hidden = c.is_automatic;
    instruction.textContent = c.is_automatic ? `The program controls the tinySA: ${c.frequency_mhz} MHz and ${number(c.level_dbm, 0)} dBm. Do not touch the devices and the cables.`
      : c.is_measuring ? "The program measures. Do not change the generator."
      : `Set the generator to ${c.frequency_mhz} MHz and ${number(c.level_dbm, 0)} dBm.`;
    if (document.activeElement !== level || c.is_measuring) level.value = c.level_dbm;
    measure.disabled = level.disabled = c.is_measuring;
    progress.textContent = [
      isPartOne ? `Part 1 of 2: ${c.measured_gains} of ${c.all_gains} gain settings are complete.` : "Part 2 of 2: frequency response.",
      c.message,
    ].filter(Boolean).join(" ");
    readings.replaceChildren(row("th", isPartOne ? "Gain (dB)" : "Frequency (MHz)", "Level (dBFS)", "S/N (dB)", "Offset (Hz)", ""),
      ...c.readings.map((x) => row("td", isPartOne ? number(x.gain) : String(x.frequency_mhz), number(x.dbfs, 2), number(x.snr), signed(x.offset, 0), x.problem ? `Not used: ${x.problem}` : "Correct")));
  }

  function showStored(data) {
    if (!data) {
      stored.replaceChildren(element("p", { textContent: "There is no level calibration. The program shows the level only in dBFS." }));
      return;
    }
    const first = data.corrections.find((x) => x !== null);
    stored.replaceChildren(
      element("p", { textContent: `Calibrated on ${data.date}. Uncertainty of the generator: ${number(data.generator_uncertainty)} dB.` }),
      element("table", { className: "numbers" }, element("tbody", {}, row("th", "Gain (dB)", "Input for 0 dBFS (dBµV)", "Real gain change (dB)"),
        ...data.gains.map((gain, n) => {
          const correction = data.corrections[n];
          return row("td", number(gain), correction === null ? "Not measured" : number(correction, 2), correction === null ? "" : number(first - correction, 2));
        }))),
      element("table", { className: "numbers" }, element("tbody", {}, row("th", "Frequency (MHz)", "Correction (dB)"),
        ...data.points.map((point) => row("td", String(point.frequency / 1e6), signed(point.correction, 2))))),
      element("div", { className: "actions" }, button("Delete the level calibration", () => {
        if (confirm("Delete the level calibration of this receiver?")) send({ command: "delete_level_calibration" });
      })));
  }

  let shown = null;
  return {
    node: element("div", { className: "screen" }, element("div", { className: "columns" },
      element("div", { className: "screen" },
        card(["Clock of the dongle ", profileName], clockForm,
          element("p", {}, "Measured with the active station: ", estimate, " ", use),
          element("p", { className: "muted", textContent: "This value is the mean of up to 20 s. It is correct only if the frequency of the station or generator is more accurate than the dongle. For most FM stations this is not true." })),
        card("Clock error from base stations", clockStatus, clockText, clockTable, element("div", { className: "actions" }, useClock, findClock, cancelClock)),
        card("Input level in dBµV", planForm, steps)),
      card("Stored level calibration", stored))),
    state(state) {
      const { profile, receiver: name, calibration: active } = state;
      showSteps(active);
      showClock(state);
      // The user can type while the state changes for a different reason.
      const next = JSON.stringify([name, profile]);
      if (shown === next) return;
      shown = next;
      profileName.textContent = name ? `Profile ${name}` : "Start the receiver first";
      ppm.value = profile?.ppm ?? "";
      showStored(profile?.level);
    },
    report({ clock_error: value }) {
      measured = value;
      estimate.textContent = value === null ? "–" : `${signed(value, 2)} ppm`;
      use.disabled = value === null;
    },
  };
}

function settings() {
  const form = element("form", { className: "settings" });
  let inputs = {};
  const add = (key, input, read) => {
    input.id = `setting-${key}`;
    inputs[key] = () => read(input);
    return input;
  };
  const choice = (key, options, value) => add(key,
    element("select", {}, ...options.map(([id, name]) => element("option", { textContent: name, selected: id === value }))),
    (input) => options[input.selectedIndex][0]);
  /** Only a value that is optional can be empty. */
  const numeric = (key, value, properties = {}) => add(key,
    element("input", { type: "number", step: "any", required: true, value: value ?? "", ...properties }), (input) => (input.value === "" ? null : Number(input.value)));
  const check = (key, value) => add(key, element("input", { type: "checkbox", checked: value }), (input) => input.checked);
  /** Slider. The label shows its value as the text `describe(value)`. */
  const slider = (key, name, { min, max, step }, value, describe, help) => {
    const input = add(key, element("input", { type: "range", min, max, step, value }), ({ value: text }) => Number(text));
    const shown = element("output", { htmlFor: input.id });
    input.oninput = () => { shown.textContent = describe(Number(input.value)); };
    input.oninput();
    return field([name, shown], input, help);
  };
  const string = (key, value) => add(key, element("input", { value: value ?? "" }), (input) => input.value.trim() || null);
  /** The active device is in the list, also if it is not connected. */
  const deviceOptions = (list, current, first) => {
    const options = [[null, first], ...list.map(({ id, name }) => [id, name])];
    return current && !options.some(([id]) => id === current) ? [...options, [current, `${current} (not connected)`]] : options;
  };

  function show() {
    if (!app.state) return;
    const s = app.state.settings;
    inputs = {};
    const gains = app.state.gains.map((gain) => [gain, `${gain.toFixed(1)} dB`]);
    if (s.gain !== null && !gains.some(([gain]) => gain === s.gain)) gains.push([s.gain, `${s.gain} dB`]);
    form.replaceChildren(
      card("Source",
        field("Source", choice("source", [["rtl_sdr", "RTL-SDR dongle"], ["simulator", "Simulator"], ["sound_card", "Sound card (MPX)"], ["file", "File"]], s.source),
          "The signal that the program measures. The simulator makes a test station, thus you can try the program without a dongle."),
        field("Dongle", choice("device", deviceOptions(app.devices.dongles, s.device, "First dongle"), s.device),
          "Select a dongle if more than one is connected. If a new dongle is not in the list, click Look for devices."),
        field("Calibration profile", string("profile", s.profile),
          "Each profile has its own clock error (ppm) and level calibration, which you set in the screen Calibration. Empty: the serial number of the dongle. If two dongles have the same serial number, type a different name for each one."),
        field("Gain", choice("gain", [[null, "Automatic"], ...gains], s.gain),
          "Amplification in the dongle. Automatic finds the best value each time you tune to a station. If you select a value, a gain that is too high overloads the converter, and a gain that is too low adds noise."),
        field("Frequency offset (kHz)", numeric("offset_khz", s.offset_khz),
          "The dongle is tuned below the station by this value. With +600 kHz and 104.5 MHz, it is tuned to 103.9 MHz. Change it if a strong station or an interference disturbs the measurement. For the emissions in the ANATEL report, use 450 kHz or less. Do not use −200 to +200 kHz: the center of the receiver is then in the channel, and its error disturbs the measurement."),
        field("Channel filter (kHz)", numeric("bandwidth_khz", s.bandwidth_khz),
          "Width of the filter around the station, from 50 to 400 kHz. 300 kHz is best. A lower value removes a strong adjacent station, but the peak deviation is then too low."),
        field("Loss before the dongle (dB)", numeric("loss_db", s.loss_db),
          "Loss of the cable and the attenuator between the antenna and the dongle. The program adds it to the input level in dBµV. For an amplifier, type a negative value. It has no effect without a level calibration."),
        field("Supply an antenna amplifier (4.5 V)", check("bias_tee", s.bias_tee),
          "Puts 4.5 V on the antenna connector of the dongle. Use it only if an amplifier needs this supply. The voltage can damage other equipment, for example a signal generator.")),
      card("Measurement",
        field("De-emphasis", choice("deemphasis", [["Us50", "50 µs"], ["Us75", "75 µs"]], s.deemphasis),
          "Decreases the high audio frequencies, which the station increases before transmission. 50 µs: Europe and most countries. 75 µs: America. It changes the audio, its levels and the loudness, but not the deviation."),
        field("Peak detector", choice("peak_response", [["Instant", "Instant (true peak)"], ["Us125", "125 µs"], ["Us250", "250 µs"], ["Us500", "500 µs"], ["Ms1", "1 ms"]], s.peak_response),
          "Time that a peak needs to get its full reading. Instant shows all peaks. The other values decrease the effect of noise, but short peaks of a stereo signal are then too low."),
        slider("deviation_bandwidth_khz", "Measure deviation up to ", { min: 60, max: FULL_BANDWIDTH_KHZ, step: 1 }, s.deviation_bandwidth_khz,
          (khz) => `${khz} kHz${khz < FULL_BANDWIDTH_KHZ ? "" : " (no filter)"}`,
          "A lower value decreases the effect of noise, but removes the subcarriers above it. 60 kHz includes RDS. For a test of the limit, use 100 kHz."),
        field("MPX power limit (dBr)", numeric("power_limit_db", s.power_limit_db),
          "The MPX power is yellow above this limit. ITU-R BS.412 specifies 0 dBr, but not all countries use it. This does not change the measured value."),
        field("RDS crest factor", choice("practical_rds", [[false, "1.444 (standard)"], [true, "1.51 (real encoders)"]], s.practical_rds),
          "The program measures the mean RDS level and multiplies it by this factor to get the deviation. 1.444 is the theoretical value. With 1.51, the RDS deviation is 5% higher, as measured with real encoders."),
        field("Mask detector", choice("mask_detector", [["swept", "Swept (standard)"], ["realtime", "Real-time"]], s.mask_detector),
          "For the screen Mask. Swept looks at one frequency at a time, as the analyzer in ITU-R SM.1268. Real-time looks at all frequencies at the same time. It sees all short peaks and is stricter than the standard."),
        field("Speech meter", check("speech", s.speech), app.state.speech_error
          ?? "Shows the loudness and the clarity of speech in the screen Monitor. It needs the folder \"speech\" beside the program, and more processor time. This meter is experimental."),
        field("Measure RDS2", check("rds2", s.rds2),
          "Measures the additional RDS subcarriers at 66.5, 71.25 and 76 kHz. Few stations use them."),
        field("SCA 1 (kHz)", numeric("sca_1", s.sca_khz[0], { required: false }),
          "Frequency of an additional FM subcarrier from 41 to 92 kHz, for example 67 kHz. The program measures its level and its modulation. Empty: no measurement."),
        field("SCA 2 (kHz)", numeric("sca_2", s.sca_khz[1], { required: false }), "Frequency of a second subcarrier, for example 92 kHz. Empty: no measurement.")),
      card("Audio output",
        field("Output", choice("audio_output", deviceOptions(app.devices.audio_outputs, s.audio.output, "Standard output"), s.audio.output),
          "Loudspeaker or headphones for Listen. Standard output uses the selection of your system. This has no effect on the measurements.")),
      card("File as source",
        field("Path of the file", string("file", s.file),
          "For the source File. WAV file with an MPX signal, or receiver samples with 2.4 MS/s (.cu8 unsigned, .cs8 signed). For receiver samples, the frequency offset is the distance of the station from the center.")),
      card("Sound card or WAV file with an MPX signal",
        field("Input", choice("sound_card", deviceOptions(app.devices.sound_cards, s.sound_card, "First input"), s.sound_card),
          "Sound card input for the source Sound card (MPX). Connect the MPX output of a receiver, an encoder or an audio processor."),
        field("Sample rate (Hz)", numeric("sound_card_rate", s.sound_card_rate, { step: 1, min: 1 }),
          "Use 192000 Hz. The sound card must support this value. Lower usual values, such as 96000 Hz, cannot include RDS. A WAV file has its own sample rate."),
        field("Deviation for full range (kHz)", numeric("mpx_full_scale_khz", s.mpx_full_scale_khz),
          "Deviation that gives the highest value (0 dBFS) of the sound card or WAV file. All deviations depend on it. Measure a signal with a known deviation, for example a pilot of 6.75 kHz, and change this value until the reading is correct."),
        field("Channel", choice("mpx_channel", [[0, "Left"], [1, "Right"]], s.mpx_channel), "Channel of the sound card or WAV file that has the MPX signal.")),
      card("Settings file", element("p", { className: "path", textContent: app.state.settings_file }),
        element("p", { className: "muted", textContent: app.state.settings_error ?? "This file has all settings, calibrations and stored frequencies. Keep it together with the program." })),
      element("div", { className: "actions" },
        element("button", { className: "primary", textContent: "Apply" }),
        button("Look for devices", () => send({ command: "find_devices" })),
        button("Discard changes", show)));
  }

  form.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    const { sca_1: first, sca_2: second, audio_output: output, ...values } = Object.fromEntries(Object.entries(inputs).map(([key, read]) => [key, read()]));
    changeSettings({ ...values, audio: { ...(app.requested ?? app.state.settings).audio, output }, sca_khz: [first, second].filter((khz) => khz !== null) });
  };
  return {
    node: element("div", { className: "screen" }, form),
    state: (_, changed) => { if (changed || !form.children.length) show(); },
    devices: show,
  };
}

/** Audio in the browser, access from other computers and updates of the program. */
function remote() {
  const curves = select("Curves in each second", [2, 5, 10].map((n) => [n, String(n)]), local.get("curves", IS_REMOTE ? 5 : 10), (value) => {
    local.set("curves", value);
    subscribe();
  });
  const buffer = select("Buffer", [[null, "Automatic"], ...[0.3, 0.5, 1, 2, 5, 10].map((s) => [s, `${s} s`])], local.get("buffer", null), (value) => {
    local.set("buffer", value);
    player.selectBuffer(value);
  });
  const audio = new Values([
    ["Output", () => AUDIO_OUTPUTS.find(([id]) => id === audioOutput())[1]],
    ["Audio in the buffer", () => player.isOn && `${number(player.status?.waiting, 2)} s (target ${number(player.target)} s)`],
    ["Interruptions", () => player.isOn && String(player.interruptions)],
    ["Delay of the readings", () => player.isOn && Number.isFinite(player.heard) && `${number(timeline.last - player.heard, 2)} s`],
  ]);

  const enabled = element("input", { type: "checkbox" });
  const port = element("input", { type: "number", min: 1, max: 65535, required: true });
  const certificate = element("input", {});
  const key = element("input", {});
  const status = element("p", { className: "muted path" });
  const access = element("form", { className: "settings" },
    card("Access from other computers", status,
      field("Permit the access", enabled, "Other computers can then open this page with HTTPS and the password. To set or change the password, stop the program and type in its terminal: desvio75 remote. For a second password that permits only to look: desvio75 remote --view-password"),
      field("Port", port, "For access from the internet, forward this TCP port in your router to the computer with the program."),
      field("Certificate file", certificate, "Optional. PEM file with your certificate for a domain name. Empty: the program uses its own certificate, and the browser shows a warning at the first visit."),
      field("Key file", key, "Optional. PEM file with the key of the certificate."),
      element("div", { className: "actions" },
        element("button", { className: "primary", textContent: "Save" }),
        button("Start the program again", () => restart(), "The new settings operate after a new start"),
        ...(IS_REMOTE ? [button("Log out", logOut)] : []))));
  access.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    if (IS_REMOTE && !enabled.checked && !confirm("After the next start, you cannot open this page from other computers. Continue?")) return;
    send({ command: "remote", settings: {
      enabled: enabled.checked, port: Number(port.value),
      certificate_file: certificate.value.trim() || null, key_file: key.value.trim() || null,
    } });
  };
  async function restart() {
    if ((await fetch("/restart", { method: "POST" })).ok) showMessage("The program starts again…");
  }

  const file = element("input", { type: "file", required: true });
  const password = element("input", { type: "password", autocomplete: "current-password", required: true });
  const progress = element("p", { role: "status" });
  const install = element("button", { className: "primary", textContent: "Check and install" });
  const version = element("p", { className: "muted" });
  const update = element("form", { className: "settings" },
    card("Update of the program", version,
      field("New program file", file, "The file desvio75 or desvio75.exe for the computer with the program. The program checks its type, starts it for a test with your settings, and measures all test signals. Then it replaces the old version and starts the new one."),
      field("Password", password, "The password of desvio75 remote. An update always needs it."),
      progress,
      element("div", { className: "actions" }, install)));

  /** Sends the file. This older function shows the progress. */
  const upload = (token) => new Promise((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open("PUT", "/update");
    request.setRequestHeader("Authorization", `Bearer ${token}`);
    request.upload.onprogress = ({ loaded, total }) => { progress.textContent = `Upload: ${number((100 * loaded) / total, 0)}%`; };
    request.upload.onload = () => { progress.textContent = "The program checks the new version…"; };
    request.onload = () => (request.status === 200 ? resolve(request.responseText) : reject(new Error(request.responseText || `Error ${request.status}`)));
    request.onerror = () => reject(new Error("The connection stopped during the upload."));
    request.send(file.files[0]);
  });
  update.onsubmit = async (event) => {
    event.preventDefault();
    install.disabled = true;
    progress.className = "";
    progress.textContent = "The program checks the password…";
    try {
      const permit = await fetch("/update/permit", { method: "POST", body: JSON.stringify({ password: password.value }) });
      if (!permit.ok) throw new Error(await permit.text());
      const installed = await upload(await permit.text());
      progress.textContent = `Version ${installed} starts now. This page opens again after some seconds.`;
    } catch (error) {
      progress.className = "status critical";
      progress.textContent = `${error.message} The old version continues.`;
      install.disabled = false;
    }
    password.value = "";
  };

  return {
    node: element("div", { className: "screen" },
      IS_REMOTE ? card("Audio in this browser", element("div", { className: "toolbar" }, buffer, curves), audio.node,
        element("p", { className: "muted", textContent: "Select Opus or FLAC in the page header and click Listen. The page then shows each reading when you hear the audio of the same time. A larger buffer prevents interruptions on a slow connection. Automatic increases the buffer after each interruption. If the connection is too slow for the curves, decrease their number." }))
        : card("Curves in this browser", element("div", { className: "toolbar" }, curves)),
      access, update),
    state({ remote: { settings: s, has_password: hasPassword }, version: text }) {
      if (!access.contains(document.activeElement)) {
        enabled.checked = s.enabled;
        port.value = s.port;
        certificate.value = s.certificate_file ?? "";
        key.value = s.key_file ?? "";
      }
      status.textContent = [
        hasPassword ? "A password is set." : "There is no password. Stop the program and type in its terminal: desvio75 remote",
        app.fingerprint ? `The access is on. SHA-256 of the certificate: ${app.fingerprint}` : "The access is off now.",
      ].join(" ");
      version.textContent = `This version: ${text}`;
    },
    report: (r) => audio.show(r),
  };
}

/** Stations of the band, changes since a reference, and harmonics of the active station. */
/** The FM band with the extended range of Brazil, from 76.1 MHz. */
const DEFAULT_SCAN = { start_mhz: 76.1, stop_mhz: 108, seconds: 5 };

function scan() {
  const mhzInput = (id) => element("input", { id, type: "number", min: 64, max: 108, step: 0.1, required: true });
  const saved = store.get("scan_plan", DEFAULT_SCAN);
  const [from, to] = [mhzInput("scan-start"), mhzInput("scan-stop")];
  [from.value, to.value] = [saved.start_mhz, saved.stop_mhz];
  let { seconds } = saved;
  const time = select("Time for each group", [2, 3, 5, 10, 20].map((s) => [s, `${s} s`]), seconds, (value) => { seconds = value; });
  time.title = "The program measures the stations of a group at the same time. A longer time finds more RDS names.";
  const begin = element("button", { className: "primary", textContent: "Start the scan" });
  const cancel = button("Cancel", () => send({ command: "cancel_test" }));
  const progress = element("progress", { max: 1, value: 0 });
  const progressText = element("p", { className: "muted" });
  const form = element("form", { className: "toolbar" },
    element("label", { htmlFor: from.id }, "From", from, "to", to, "MHz"), time, begin, cancel);
  form.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    const plan = { start_mhz: Number(from.value), stop_mhz: Number(to.value), seconds };
    store.set("scan_plan", plan);
    send({ command: "test_receiver", test: { scan: plan } });
  };

  const plot = new Plot({ x: { min: DEFAULT_SCAN.start_mhz, max: DEFAULT_SCAN.stop_mhz, label: "Frequency (MHz)" }, y: { min: -110, max: -30, label: "Level (dB)" }, unit: "dB", xUnit: "MHz",
    onPick: (mhz) => {
      const station = nearest(mhz);
      if (station && !testing) tune(station.frequency_mhz);
    } });
  plot.canvas.title = "Click a station to tune to it";
  let stations = [];
  let testing = false;
  const nearest = (mhz) => stations.toSorted((a, b) => Math.abs(a.frequency_mhz - mhz) - Math.abs(b.frequency_mhz - mhz))[0];

  const summary = element("p", { className: "muted" });
  const rows = element("tbody");
  const carriers = element("p", { className: "muted" });
  const table = element("table", { className: "list" },
    element("thead", {}, element("tr", {}, ...["MHz", "Name", "PI", "Program type", "Level", "C/N", "Peak", "Pilot", "RDS", "Offset", "Remarks", ""].map((name) => element("th", { textContent: name })))),
    rows);

  const levelText = ({ dbuv, level }) => (dbuv === null ? `${number(level)} dB` : `${number(dbuv)} dBµV`);
  const piText = (pi) => (pi === null ? "–" : pi.toString(16).toUpperCase().padStart(4, "0"));
  const nameOf = ({ ps, pi }) => ps?.trim() || (pi === null ? "no RDS" : `PI ${piText(pi)}`);
  /** Each remark has a state and a text. */
  const remarks = (s) => [
    s.is_receiver_product && ["critical", "Made in the dongle"],
    s.same_audio_mhz !== null && ["warning", `Same audio as ${number(s.same_audio_mhz)} MHz`],
    s.is_overloaded && ["warning", "Converter overload"],
    s.is_receiver_product === null && ["", "Origin not checked"],
  ].filter(Boolean);

  function row(s) {
    const noise = element("td", { className: `status ${noiseState(s.carrier_to_noise)}`, textContent: s.carrier_to_noise === null ? "–" : `${number(s.carrier_to_noise, 0)} dB` });
    // The scan is a fast preview with a narrow filter, thus the peak has no result.
    const peak = element("td", { textContent: withUnit(s.peak) });
    const name = element("td", { className: "text" }, element("strong", { textContent: s.ps?.trim() || "–", title: s.radio_text ?? "" }));
    const hasRds = s.pi !== null;
    return element("tr", {}, element("td", { className: "text", textContent: number(s.frequency_mhz, 1) }), name,
      element("td", { className: "text", textContent: piText(s.pi) }),
      element("td", { className: "text", textContent: (s.pty !== null && PROGRAM_TYPES[s.pty]) || "–" }),
      element("td", { textContent: levelText(s) }), noise, peak,
      element("td", { textContent: s.is_stereo ? withUnit(s.pilot) : "Mono" }),
      element("td", { textContent: hasRds ? withUnit(s.rds) : "–" }),
      element("td", { textContent: `${signed(s.carrier_offset, 0)} Hz` }),
      element("td", { className: "text" }, ...remarks(s).map(([state, text]) => element("div", { className: `status ${state}`, textContent: text }))),
      element("td", { className: "text" }, button("Tune", () => tune(s.frequency_mhz))));
  }

  const csv = button("Save as CSV", () => {
    const columns = ["frequency_mhz", "ps", "pi", "pty", "level", "dbuv", "carrier_to_noise", "carrier_offset", "is_stereo", "peak", "pilot", "rds", "radio_text", "is_receiver_product", "same_audio_mhz"];
    const cell = (value, name) => {
      const text = name === "pi" && value !== null ? piText(value) : String(value ?? "");
      // Spreadsheets execute a text that starts with one of these characters. A station can send any text.
      return `"${(typeof value === "string" ? text.replace(/^[=+\-@\t\r]/, "'$&") : text).replaceAll('"', '""')}"`;
    };
    const lines = [columns.join(","), ...stations.map((s) => columns.map((name) => cell(s[name], name)).join(","))];
    const url = URL.createObjectURL(new Blob([`\ufeff${lines.join("\r\n")}`], { type: "text/csv" }));
    element("a", { href: url, download: "desvio75_scan.csv" }).click();
    URL.revokeObjectURL(url);
  });

  const reference = element("p", { className: "muted" });
  const changes = element("ul", { className: "changes" });
  const useAsReference = button("Use this scan as the reference", () => send({ command: "store_reference" }));
  const removeReference = button("Delete the reference", () => { if (confirm("Delete the reference?")) send({ command: "delete_reference" }); });
  const changeText = (c) => {
    const known = stations.find((s) => s.frequency_mhz === c.frequency_mhz);
    const label = known && `${number(c.frequency_mhz)} MHz (${nameOf(known)})`;
    switch (c.change) {
      case "new": return ["critical", `New: ${label}`];
      case "missing": return ["warning", `Missing: ${number(c.station.frequency_mhz)} MHz (${nameOf(c.station)})`];
      case "identification": return ["critical", `Different station: ${label}, PI ${piText(c.before)} before`];
      default: return ["warning", `Level: ${label}, ${signed(c.difference, 0)} dB`];
    }
  };

  const findHarmonics = button("Search for harmonics", () => send({ command: "test_receiver", test: "harmonics" }));
  const harmonicText = element("p", { className: "muted" });
  const harmonicRows = element("tbody");
  const harmonicTable = element("table", { className: "list" },
    element("thead", {}, element("tr", {}, ...["", "Frequency", "Level", "Result"].map((name) => element("th", { textContent: name })))), harmonicRows);
  const ORIGINS = {
    none: ["", "No signal found"], station: ["critical", "Harmonic of the station"],
    receiver: ["warning", "Made in the dongle"], unknown: ["warning", "Different transmitter, or too weak to identify"],
  };

  function showHarmonics(h) {
    harmonicTable.hidden = !h || h.is_too_weak;
    harmonicText.textContent = !h ? "The search takes approximately 15 s. It uses the station that is active now."
      : h.is_too_weak ? `${number(h.frequency_mhz)} MHz is too weak for this search.`
        : `Station: ${number(h.frequency_mhz)} MHz. The levels are relative to the station. "Below" is the limit of the dongle, thus it does not prove that there is no harmonic with a lower level.`;
    harmonicRows.replaceChildren(...(h?.harmonics ?? []).map((x) => element("tr", {},
      element("td", { className: "text", textContent: `${x.number}.` }),
      element("td", { className: "text", textContent: `${number(x.frequency_mhz)} MHz` }),
      element("td", { className: "text", textContent: `${x.origin === "none" ? "below " : ""}${number(x.level, 0)} dB` }),
      element("td", { className: `text status ${ORIGINS[x.origin][0]}`, textContent: ORIGINS[x.origin][1] + (x.pilot_ratio === null ? "" : ` (pilot × ${number(x.pilot_ratio, 2)})`) }))));
  }

  function showScan(result) {
    stations = result?.stations ?? [];
    csv.disabled = useAsReference.disabled = !result?.is_complete;
    summary.textContent = !result ? "The scan interrupts the measurements for approximately two minutes."
      : `${stations.length} stations from ${number(result.start_mhz)} to ${number(result.stop_mhz)} MHz${result.is_complete ? "" : ". The scan is not complete"}`;
    rows.replaceChildren(...stations.map(row));
    table.hidden = !stations.length;
    carriers.textContent = !result?.is_complete ? "" : !result.carriers.length ? "No other carriers."
      : `Other carriers: ${result.carriers.map((c) => `${number(c.frequency_mhz, 3)} MHz (${number(c.level, 0)} dB${c.is_dongle_clock ? ", clock of the dongle" : ""})`).join(", ")}`;
    if (!result?.curve.length) return;
    Object.assign(plot.x, { min: result.start_mhz, max: result.stop_mhz });
    const values = result.curve.filter((v) => v > -149);
    Object.assign(plot.y, { min: Math.floor(Math.min(...values) / 10) * 10, max: Math.ceil(Math.max(...values) / 10) * 10 });
    plot.show([{ name: "Level", color: "series-1", x0: result.start_mhz, dx: result.curve_step_mhz, y: result.curve, thin: true, fill: true }]);
  }

  let last = "";
  return {
    node: element("div", { className: "screen" },
      card("Band scan", form, progress, progressText),
      element("div", { className: "diagrams single" }, card(["Levels ", element("small", { textContent: "in 20 kHz, relative to the converter and minus the gain" })], plot.node)),
      card("Stations", summary, element("div", { className: "wide-table" }, table), carriers, element("div", { className: "actions" }, csv)),
      card(["Changes ", element("small", { textContent: "new, missing and different stations" })], reference, changes, element("div", { className: "actions" }, useAsReference, removeReference)),
      card(["Harmonics ", element("small", { textContent: "of the active station" })], harmonicText, element("div", { className: "wide-table" }, harmonicTable), element("div", { className: "actions" }, findHarmonics))),
    state({ tests, test_progress: part, running, changes: list, reference_date: date }) {
      testing = part !== null;
      begin.disabled = findHarmonics.disabled = testing || !running;
      cancel.hidden = progress.hidden = !testing;
      progress.value = part ?? 0;
      progressText.textContent = testing ? `${number(100 * part, 0)}%. The measurements are interrupted.` : "";
      // The table must not change without new data, because the user can click a button.
      const data = JSON.stringify([tests.scan, tests.harmonics, date, list, testing]);
      if (data === last) return;
      last = data;
      showScan(tests.scan);
      showHarmonics(tests.harmonics);
      reference.textContent = !date ? "There is no reference. Store a scan as the reference. After each new scan, this list then shows the changes."
        : !tests.scan?.is_complete ? `Reference of ${date}. Start a scan to see the changes.`
          : `Reference of ${date}: ${list.length ? `${list.length} changes` : "no changes"}.`;
      removeReference.hidden = !date;
      changes.replaceChildren(...list.map(changeText).map(([state, text]) => element("li", { className: `status ${state}`, textContent: text })));
    },
  };
}

/** Reads the CSV text of a log file. The texts have quotation marks. */
function parseLog(text) {
  const cells = (line) => [...line.matchAll(/(?:^|,)(?:"((?:[^"]|"")*)"|([^",]*))/g)].map(([, quoted, plain]) => quoted?.replaceAll('""', '"') ?? plain);
  const [header, ...lines] = text.replace("\ufeff", "").split(/\r?\n/).filter(Boolean);
  if (!header) return { names: [], rows: [] };
  const names = cells(header);
  return { names, rows: lines.map((line) => logRow(names, cells(line))) };
}
const logRow = (names, cells) => Object.fromEntries(names.map((name, n) => [name, cells[n] ?? ""]));

/** Sends new settings of the log or of the alarms. The other ones do not change. */
function changeMonitoring(changes, password) {
  showMessage(null);
  send({ command: "monitoring", settings: { ...app.state.monitoring.settings, ...changes }, email_password: password || null });
}

/** Quantities in the graph of the log: column, name, unit and limits. */
const LOG_QUANTITIES = [
  ["peak_max_khz", "Highest peak deviation", "kHz", [75]], ["mpx_power_mean_dbr", "Mean MPX power", "dBr", []],
  ["mpx_power_60s_max_dbr", "Highest 60 s MPX power", "dBr", []], ["pilot_khz", "Pilot", "kHz", [6, 7.5]], ["rds_khz", "RDS", "kHz", []],
  ["rds_errors_percent", "RDS errors", "%", []], ["carrier_to_noise_min_db", "Lowest C/N", "dB", [40]],
  ["level_dbuv", "Input level", "dBµV", []], ["level_dbfs", "Converter level", "dBFS", []], ["carrier_offset_hz", "Carrier offset", "Hz", []],
  ["loudness_lufs", "Loudness", "LUFS", []], ["left_db", "Left", "dB", []], ["right_db", "Right", "dB", []],
];

/** Log of the active station or of a list of stations. */
function logger() {
  const logs = element("input", { id: "log-on", type: "checkbox" });
  const rotates = element("input", { id: "log-rotates", type: "checkbox" });
  const seconds = element("input", { id: "log-seconds", type: "number", min: 5, max: 3600, step: 1, required: true });
  const days = element("input", { id: "log-days", type: "number", min: 1, max: 3650, step: 1, required: true });
  const list = element("textarea", { id: "log-list", rows: 8, spellcheck: false, placeholder: "104.5; Name of the station; B045" });
  const status = element("p", { className: "muted path" });

  const channelLine = ({ frequency_mhz: mhz, name, pi }) => [mhz, name ?? "", pi == null ? "" : pi.toString(16).toUpperCase().padStart(4, "0")].join("; ").replace(/[; ]+$/, "");
  function parseChannel(line) {
    const [mhz, name = "", pi = ""] = line.split(";").map((part) => part.trim());
    const frequency = Number(mhz.replace(",", "."));
    if (!(frequency >= 24 && frequency <= 1700) || (pi && !/^[0-9a-f]{4}$/i.test(pi))) throw new Error(`This line is not correct: ${line}`);
    return { frequency_mhz: frequency, name, pi: pi ? parseInt(pi, 16) : null };
  }
  const lines = () => list.value.split("\n").map((line) => line.trim()).filter(Boolean);
  /** Adds the stations that are not in the list. */
  function add(channels) {
    const known = new Set(lines().map((line) => parseFloat(line.replace(",", "."))));
    list.value = [...lines(), ...channels.filter((c) => !known.has(c.frequency_mhz)).map(channelLine)].join("\n");
  }
  const addFavorites = button("Add the stored frequencies", () => add(store.get("favorites", []).map((mhz) => ({ frequency_mhz: mhz }))));
  const addScan = button("Add the stations of the scan", () => add(app.state.tests.scan.stations
    .filter((s) => !s.is_receiver_product).map(({ frequency_mhz, ps, pi }) => ({ frequency_mhz, name: ps?.trim().replaceAll(";", ","), pi }))));

  const form = element("form", { className: "settings" },
    card("Log",
      field("Write a log", logs, "The program writes one line into a CSV file after each interval. It also continues after an error of the receiver. After a start of the program, it continues when you press Start."),
      field("Interval (s)", seconds, "Time of each line, and time at each station of the list. For the MPX power of 60 s, use 70 s or more."),
      field("Change between the stations of the list", rotates, "The receiver goes from one station to the next one. You cannot listen to one station without interruptions during this time."),
      field("Stations", element("div", {}, list, element("div", { className: "actions" }, addFavorites, addScan)), "One station in each line, 50 or less: the frequency in MHz, and optionally a name and the PI. The PI is necessary only for the alarm \"Wrong station\"."),
      field("Keep the files (days)", days, "The program deletes older files."),
      status,
      element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" }))));
  form.onsubmit = (event) => {
    event.preventDefault();
    try {
      changeMonitoring({ logs: logs.checked, rotates: rotates.checked, seconds: Number(seconds.value), keep_days: Number(days.value), channels: lines().map(parseChannel) });
    } catch (error) {
      showMessage(error.message);
    }
  };

  let [file, rows, names] = [null, [], []];
  let [quantity, station] = [LOG_QUANTITIES[0], null];
  /** Text for the hours since midnight. */
  const clock = (hours) => new Date(Math.round(hours * 3600) * 1e3).toISOString().slice(11, 16);
  const plot = new Plot({ x: { min: 0, max: 24, label: "Time", format: clock }, y: { min: 0, max: 100, label: "" }, unit: "" });
  const files = element("select", { id: "log-file", ariaLabel: "Log file" });
  const quantities = select("Quantity", LOG_QUANTITIES.map((q) => [q, q[1]]), quantity, (value) => { quantity = value; draw(); });
  const stations = element("select", { id: "log-station", ariaLabel: "Station" });
  stations.onchange = () => { station = stations.value; draw(); };
  const download = element("a", { textContent: "Download" });
  const empty = element("p", { className: "muted", textContent: "There is no log file. Switch on the log." });
  const toolbar = element("div", { className: "toolbar" }, files, stations, quantities, download);
  const latest = element("tbody");
  const COLUMNS = [["time", "Time"], ["frequency_mhz", "MHz"], ["station", "Name"], ["pi", "PI"], ["carrier_to_noise_min_db", "C/N (dB)"], ["peak_max_khz", "Peak (kHz)"],
    ["overshoots_75_khz", "> 75 kHz"], ["mpx_power_mean_dbr", "Power (dBr)"], ["pilot_khz", "Pilot (kHz)"], ["rds_khz", "RDS (kHz)"], ["loudness_lufs", "LUFS"]];

  /** Hours since midnight, in the local time of the log. */
  const hour = ({ time }) => { const [h, m, s] = time.slice(11, 19).split(":").map(Number); return h + m / 60 + s / 3600; };

  function draw() {
    const [column, name, unitName, limits] = quantity;
    const points = rows.filter((row) => row.frequency_mhz === station && row[column] !== "").map((row) => [hour(row), Number(row[column])]);
    // A line between two points with a long time between them would be wrong.
    const interval = Math.max(3, ...points.slice(1, 50).map(([x], n) => (x - points[n][0]) * 60)) / 60;
    const xs = [];
    const y = [];
    points.forEach(([x, value], n) => {
      if (n && x - points[n - 1][0] > 2 * interval) { xs.push(x); y.push(null); }
      xs.push(x);
      y.push(value);
    });
    const values = [...points.map(([, value]) => value), ...limits];
    const [low, high] = values.length ? [Math.min(...values), Math.max(...values)] : [0, 1];
    const space = Math.max((high - low) * 0.15, 0.5);
    Object.assign(plot.y, { min: low - space, max: high + space, label: `${name} (${unitName})` });
    const [first, last] = points.length ? [points[0][0], points.at(-1)[0]] : [0, 24];
    Object.assign(plot.x, { min: first, max: Math.max(last, first + 0.05) });
    plot.unit = unitName;
    plot.show([{ name, color: "series-1", xs, dx: 24, y }], { lines: limits.map((limit) => ({ y: limit, name: `${limit} ${unitName}` })) });
  }

  function show() {
    const last = new Map(rows.map((row) => [row.frequency_mhz, row]));
    const all = [...last.keys()].sort((a, b) => a - b);
    if (!all.includes(station)) station = all[0] ?? null;
    if (stations.length !== all.length || document.activeElement !== stations) {
      stations.replaceChildren(...all.map((mhz) => element("option", { value: mhz, textContent: `${mhz} MHz ${last.get(mhz).station}`, selected: mhz === station })));
    }
    latest.replaceChildren(...all.map((mhz) => element("tr", {}, ...COLUMNS.map(([column]) => element("td", {
      className: "text", textContent: (column === "time" ? last.get(mhz).time.slice(11, 19) : last.get(mhz)[column]) || "–" })))));
    draw();
  }

  async function load(name) {
    file = name;
    download.href = `/logs/${name}`;
    const answer = await fetch(`/logs/${name}`);
    if (!answer.ok || file !== name) return;
    ({ names, rows } = parseLog(await answer.text()));
    show();
  }
  files.onchange = () => load(files.value);

  const result = card("Results", empty, toolbar, element("div", { className: "wide-table" }, element("table", { className: "list" },
    element("thead", {}, element("tr", {}, ...COLUMNS.map(([, title]) => element("th", { textContent: title })))), latest)), plot.node);
  let shownSettings = "";
  return {
    node: element("div", { className: "screen" }, form, element("div", { className: "diagrams single" }, result)),
    state({ monitoring: { settings: s, files: all, directory, error }, tests }) {
      const text = JSON.stringify(s);
      if (text !== shownSettings) {
        shownSettings = text;
        [logs.checked, rotates.checked, seconds.value, days.value] = [s.logs, s.rotates, s.seconds, s.keep_days];
        list.value = s.channels.map(channelLine).join("\n");
      }
      addScan.disabled = !tests.scan?.stations.length;
      status.className = error ? "status critical path" : "muted path";
      status.textContent = error ? `The program cannot write the log. ${error}` : `Directory: ${directory}`;
      const days_ = all.map((f) => f.name).filter((name) => name !== "alarms.csv");
      empty.hidden = days_.length > 0;
      toolbar.hidden = !days_.length;
      if (days_.join() === [...files.options].map((o) => o.value).join()) return;
      // The newest file is first. Follow it, but stay at an older one that the user selected.
      const follows = file === null || file === files.options[0]?.value;
      files.replaceChildren(...days_.map((name) => element("option", { value: name, textContent: name.replace(".csv", ""), selected: !follows && name === file })));
      if (follows && days_.length) load(days_[0]);
    },
    log(line) {
      if (!names.length || file !== files.options[0]?.value) return;
      const row = parseLog(`${names.join(",")}\n${line}`).rows[0];
      // The file can already contain this line.
      if (!row.time.startsWith(file.slice(0, 10)) || rows.some((r) => r.time === row.time)) return;
      rows.push(row);
      show();
    },
  };
}

/** Explanation of each alarm, and the unit of its limit. */
const ALARMS = {
  receiver: ["Receiver stops", "The dongle or a different source does not operate. The program tries to start it again each 10 s."],
  no_signal: ["No signal", "The carrier is missing, or the C/N is below the limit. During this alarm, there are no other alarms of the station.", "dB"],
  level: ["Input level is low", "Needs a level calibration.", "dBµV"],
  peak: ["Peak deviation is high", "Peaks above the limit in each second of the time. 77 kHz is 75 kHz with the measurement uncertainty.", "kHz"],
  power: ["MPX power is high", "Mean value of 60 s, compared with the limit in Settings. The time at the station must be 70 s or more."],
  pilot: ["Pilot is wrong", "The pilot is missing, or not from 8% to 10%."],
  rds: ["RDS is missing", "The program receives no RDS data."],
  wrong_station: ["Wrong station", "The PI is different from that in the list of the screen Logger."],
  silence: ["Silence", "Both audio channels are below the limit, relative to 75 kHz.", "dB"],
  one_channel: ["One audio channel is missing", "The difference between left and right is larger than the limit.", "dB"],
  reflections: ["Reflections (multipath)", "The location is not suitable as in ITU-R SM.1268, and the AM depth is above the limit. A change shows a problem of your antenna or of the propagation.", "%"],
  pilot_am: ["Pilot AM is high", "A clipper for the full MPX signal or the link to the transmitter changes the pilot. Reflections also increase the value.", "%"],
};

/** Rules, active alarms and messages. */
function alarms() {
  const master = element("input", { id: "alarms-on", type: "checkbox" });
  const active = element("ul", { className: "changes" });
  const events = element("tbody");
  const none = element("p", { className: "muted" });

  const rules = Object.entries(ALARMS).map(([kind, [name, help, unitName]]) => {
    const on = element("input", { id: `alarm-${kind}`, type: "checkbox" });
    const limit = element("input", { type: "number", step: "any", required: true, ariaLabel: `Limit of ${name}` });
    const seconds = element("input", { type: "number", min: 0, max: 3600, required: true, ariaLabel: `Time of ${name}` });
    const hasTime = kind !== "receiver";
    return { kind, on, limit, seconds, hasLimit: Boolean(unitName), node: element("tr", {},
      element("td", { className: "text" }, element("label", {}, on, " ", element("strong", { textContent: name })), element("small", { className: "muted", textContent: help })),
      element("td", { className: "text unit" }, ...(unitName ? [limit, ` ${unitName}`] : ["–"])),
      element("td", { className: "text unit" }, ...(hasTime ? [seconds, " s"] : ["–"]))) };
  });
  const ruleForm = element("form", { className: "settings" },
    card("Rules", field("Use the alarms", master, "The alarms are for the active station, or for all stations of the list if the screen Logger changes between them."),
      element("table", { className: "rules" }, element("thead", {}, element("tr", {}, ...["Alarm", "Limit", "Time"].map((name) => element("th", { textContent: name })))),
        element("tbody", {}, ...rules.map((rule) => rule.node))),
      element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" }))));
  ruleForm.onsubmit = (event) => {
    event.preventDefault();
    changeMonitoring({ has_alarms: master.checked, rules: Object.fromEntries(rules.map(({ kind, on, limit, seconds, hasLimit }) =>
      [kind, { is_on: on.checked, limit: hasLimit ? Number(limit.value) : null, seconds: Number(seconds.value) }])) });
  };

  const input = (id, properties = {}) => element("input", { id: `notify-${id}`, ...properties });
  const emailOn = input("email", { type: "checkbox" });
  const [server, user, from, to, syslog, snmp, community] = ["server", "user", "from", "to", "syslog", "snmp", "community"].map((id) => input(id, { maxLength: 300 }));
  const port = input("port", { type: "number", min: 1, max: 65535, required: true });
  const password = input("password", { type: "password", autocomplete: "new-password" });
  const security = element("select", { id: "notify-security" }, ...[["tls", "TLS (usually port 465)"], ["starttls", "STARTTLS (usually port 587)"], ["none", "None (local server)"]]
    .map(([value, textContent]) => element("option", { value, textContent })));
  security.onchange = () => { port.value = { tls: 465, starttls: 587, none: 25 }[security.value]; };
  const outcome = Object.fromEntries(["email", "syslog", "snmp"].map((kind) => [kind, element("p", { className: "muted path" })]));
  const test = button("Send a test message", () => send({ command: "test_alarm" }), "Uses the settings that are applied. The email comes after some seconds.");
  const notifyForm = element("form", { className: "settings" },
    card("Email", field("Send emails", emailOn, "Each email contains all alarms since the last one. There is one email in a minute or less."),
      field("Server", server, "SMTP server of your email provider, for example smtp.example.com."),
      field("Encryption", security, "Without encryption, a password is not possible."), field("Port", port, ""),
      field("User", user, "Empty for a server without a password."),
      field("Password", password, "Many providers need a special password for programs. The settings file contains this password without encryption, thus protect the file. If you change the server or the user, type the password again."),
      field("Sender", from, "Usually your email address."), field("Receivers", to, "One or more addresses with commas between them."), outcome.email),
    card(["Network ", element("small", { textContent: "for monitoring programs" })],
      field("Syslog server", syslog, "Address of the server for RFC 5424 messages with UDP. The usual port is 514. Empty: off."), outcome.syslog,
      field("SNMP server", snmp, "Address of the server for SNMP traps of version 2c. The usual port is 162. Empty: off."),
      field("SNMP community", community, ""), outcome.snmp),
    element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" }), test));
  notifyForm.onsubmit = (event) => {
    event.preventDefault();
    changeMonitoring({ notify: {
      email: { is_on: emailOn.checked, server: server.value.trim(), port: Number(port.value), security: security.value, user: user.value.trim(), from: from.value.trim(), to: to.value.trim() },
      syslog: syslog.value.trim(), snmp: snmp.value.trim(), snmp_community: community.value.trim(),
    } }, password.value);
    password.value = "";
  };

  let shownSettings = "";
  return {
    node: element("div", { className: "screen" }, card("Active alarms", none, active), control(ruleForm), control(notifyForm),
      card(["Last events ", element("small", { textContent: "since the start of the program" })], element("table", { className: "limits files" }, events),
        element("p", {}, element("a", { href: "/logs/alarms.csv", textContent: "Download all events" })))),
    state({ monitoring: m }) {
      const text = JSON.stringify(m.settings);
      if (app.canChange && text !== shownSettings) {
        shownSettings = text;
        const { email, ...n } = m.settings.notify;
        master.checked = m.settings.has_alarms;
        for (const { kind, on, limit, seconds } of rules) {
          const rule = m.settings.rules[kind];
          [on.checked, limit.value, seconds.value] = [rule.is_on, rule.limit ?? "", rule.seconds];
        }
        emailOn.checked = email.is_on;
        [server.value, port.value, security.value, user.value, from.value, to.value] = [email.server, email.port, email.security, email.user, email.from, email.to];
        [syslog.value, snmp.value, community.value] = [n.syslog, n.snmp, n.snmp_community];
      }
      password.placeholder = m.has_email_password ? "The password is stored" : "";
      for (const [kind, node] of Object.entries(outcome)) {
        const value = m.results?.[kind];
        node.hidden = !value;
        if (!value) continue;
        const error = value.Err;
        node.className = `status path ${error ? "critical" : "good"}`;
        node.textContent = error ? `The last message failed: ${error}` : kind === "email" ? "The server accepted the last email" : "The last message was sent. This protocol gives no confirmation.";
      }
      none.textContent = !m.settings.has_alarms ? "The alarms are off." : m.active.length ? "" : "There is no alarm.";
      active.replaceChildren(...m.active.map((e) => element("li", { className: "status critical", textContent: `${e.text} (since ${e.time})` })));
      events.replaceChildren(...m.events.map((e) => element("tr", {}, element("td", { className: "text", textContent: e.time }),
        element("td", { className: `status ${e.is_start ? "critical" : ""}`, textContent: e.is_start ? "Alarm" : "End" }), element("td", { className: "text", textContent: e.text }))));
    },
  };
}

const sizeText = (bytes) => (bytes < 1e6 ? `${number(bytes / 1e3, 0)} kB` : bytes < 1e9 ? `${number(bytes / 1e6)} MB` : `${number(bytes / 1e9, 2)} GB`);

/** Recordings of the audio, the MPX signal and the receiver samples. */
function recorder() {
  const audio = element("input", { id: "rec-audio", type: "checkbox" });
  const format = element("select", { id: "rec-format" }, ...[["opus_64", "Opus 64 kbit/s (29 MB per hour)"], ["opus_128", "Opus 128 kbit/s (58 MB per hour)"], ["opus_256", "Opus 256 kbit/s (115 MB per hour)"], ["flac", "FLAC (300 to 450 MB per hour)"]]
    .map(([value, textContent]) => element("option", { value, textContent })));
  const minutes = element("select", { id: "rec-minutes" }, ...[10, 15, 30, 60, 1440].map((m) => element("option", { value: m, textContent: m === 1440 ? "1 day" : `${m} minutes` })));
  const days = element("input", { id: "rec-days", type: "number", min: 1, max: 3650, step: 1, required: true });
  const form = element("form", { className: "settings" },
    card("Audio",
      field("Record the audio", audio, "Permanent recording. After a start of the program, it continues when you press Start. Your selections for listening have no effect: the recording always has left and right, to 15 kHz, with the de-emphasis. The value of \"0 dB =\" in the page header is also the level of the recording."),
      field("Format", format, "FLAC has no loss. Opus 64 is sufficient to document the program."),
      field("Length of each file", minutes, "The files start at full times, for example at each hour. A change of the station also starts a new file."),
      field("Keep the files (days)", days, "The program deletes older audio files. It never deletes the recordings of the MPX signal and of the receiver."),
      element("div", { className: "actions" }, element("button", { className: "primary", textContent: "Apply" }))));
  form.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    send({ command: "recorder", settings: { audio: audio.checked, format: format.value, minutes: Number(minutes.value), keep_days: Number(days.value) } });
  };

  const signal = (id, name, help, seconds, limit) => {
    const time = element("input", { id: `rec-${id}`, type: "number", min: 1, max: limit, value: seconds, ariaLabel: `Time of the ${name} recording in seconds` });
    const begin = button("Start", () => { showMessage(null); send({ command: "start_recording", signal: id, seconds: Number(time.value) }); });
    const end = button("Stop", () => send({ command: "stop_recording", signal: id }));
    return field(name, element("div", { className: "toolbar" }, time, "s", begin, end), help);
  };
  const signals = element("div", { className: "settings-list" },
    signal("iq", "Receiver samples (I/Q)", "All signals in the range of 2.4 MHz, 8 bits, 288 MB in each minute. Other SDR programs can read this format (.cu8). It is the best format to repeat a measurement later.", 10, 3600),
    signal("mpx", "MPX signal", "WAV file with 300 kHz and 16 bits, 36 MB in each minute. The full range is 150 kHz deviation.", 60, 6600));

  const active = element("ul", { className: "changes" });
  const list = element("tbody");
  const status = element("p", { className: "muted path" });
  /** Settings that a recording replaces. */
  const REPLACED = ["source", "frequency_mhz", "offset_khz", "mpx_full_scale_khz", "mpx_channel"];
  const back = button("Back to the receiver", () => {
    changeSettings(store.get("settings-before", null) ?? { source: "rtl_sdr" });
    store.set("settings-before", null);
  });

  /** Uses a recording as the signal source. */
  function measure(name) {
    const { recorder: { directory }, settings } = app.state;
    const file = directory + (directory.includes("\\") ? "\\" : "/") + name;
    const [, mhz] = name.match(/_([\d.]+)MHz/) ?? [];
    const [, offset] = name.match(/_iq_(-?[\d.]+)kHz/) ?? [];
    if (settings.source !== "file") store.set("settings-before", Object.fromEntries(REPLACED.map((key) => [key, settings[key]])));
    changeSettings({ source: "file", file, ...(mhz && { frequency_mhz: Number(mhz) }), ...(offset ? { offset_khz: Number(offset) } : { mpx_full_scale_khz: 150, mpx_channel: 0 }) });
  }

  let last = "";
  return {
    node: element("div", { className: "screen" },
      card("Active recordings", active), form,
      element("form", { className: "settings" }, card(["Signals ", element("small", { textContent: "for a later analysis" })], signals)),
      card("Files", element("table", { className: "limits files" }, list), status, element("div", { className: "actions" }, back))),
    state({ recorder: r, settings, running }) {
      if (!running) this.report({ recordings: [] });
      const text = JSON.stringify(r.settings);
      if (text !== last) {
        last = text;
        [audio.checked, format.value, days.value] = [r.settings.audio, r.settings.format, r.settings.keep_days];
        if (![...minutes.options].some((o) => Number(o.value) === r.settings.minutes)) minutes.append(element("option", { value: r.settings.minutes, textContent: `${r.settings.minutes} minutes` }));
        minutes.value = r.settings.minutes;
      }
      back.hidden = settings.source !== "file";
      status.className = r.error ? "status critical path" : "muted path";
      status.textContent = r.error ?? `${r.files.length ? "" : "There are no recordings. "}Directory: ${r.directory}`;
      list.replaceChildren(...r.files.map(({ name, size }) => element("tr", {},
        element("td", { className: "text", textContent: name }), element("td", { className: "text", textContent: size ? sizeText(size) : "active" }),
        element("td", { className: "text links" }, element("a", { href: `/recordings/${name}`, download: name, textContent: "Download" }),
          ...(/\.(cu8|wav)$/.test(name) ? [button("Measure", () => measure(name), "Uses this file as the signal source")] : []),
          button("Delete", () => { if (confirm(`Delete ${name}?`)) send({ command: "delete_recording", name }); })))));
    },
    report({ recordings }) {
      active.replaceChildren(...(recordings.length ? recordings.map((r) => element("li", { className: "status good", textContent: `${r.name}: ${duration(r.seconds)}${r.total === null ? "" : ` of ${duration(r.total)}`}` }))
        : [element("li", { className: "muted", textContent: "None" })]));
    },
  };
}

/** Range of the RC value in Stereo Tool in seconds, with both signs. Between the two longest values, the
 * correction is off. */
const RC_RANGE = [0.005, 5];
/** Nearest correction that Stereo Tool permits, as a reciprocal value in 1/s. 0 is off. */
function permittedTilt(correction) {
  const [strongest, weakest] = RC_RANGE.map((seconds) => 1 / seconds);
  const size = Math.abs(correction);
  return size < weakest / 2 ? 0 : Math.sign(correction) * Math.min(strongest, Math.max(weakest, size));
}
/**
 * New RC value of the tilt correction, as its reciprocal value in 1/s.
 *
 * The signal path and the correction add their reciprocal values: rate = path − k · correction. The
 * factor k is 1. If the audio processor uses a different sign, a second measurement shows this.
 */
function correctTilt(now, before) {
  let k = 1;
  if (before && Math.abs(now.correction - before.correction) > 1e-3) {
    const measured = (before.rate - now.rate) / (now.correction - before.correction);
    if (Math.abs(measured) > 0.3 && Math.abs(measured) < 3) k = measured;
  }
  return { correction: now.correction + now.rate / k, isOpposite: k < 0 };
}

/** Adjustment of the audio processor and the exciter with test signals. */
function adjustment() {
  const signal = element("p", { className: "big" });
  const signalHelp = element("p", { className: "muted" });
  const levelStatus = element("p", { className: "status big" });
  const levelHelp = element("p", { className: "muted" });
  const saved = store.get("adjustment", { target: 75, rc: "" });
  const target = element("input", { id: "adjust-target", type: "number", min: 10, max: 150, step: "any", value: saved.target });
  const level = new Values([
    ["Deviation from the demodulated signal", (t) => `${number(t.deviation / 1e3, 2)} kHz (${number(t.deviation / 750, 2)}%)`],
    ["Deviation from the carrier and the sidebands (Bessel)", (t) => t.bessel_deviation !== null && `${number(t.bessel_deviation / 1e3, 2)} kHz (${number(t.bessel_deviation / 750, 2)}%)`],
    ["Carrier line, relative to the carrier without modulation", (t) => t.carrier_db !== null && `${number(t.carrier_db)} dB`],
    ["Carrier line disappears at", (t) => t.null_deviation !== null && `${number(t.null_deviation / 1e3, 2)} kHz`],
  ]);

  const tiltStatus = element("p", { className: "status big" });
  const tiltHelp = element("p", { className: "muted" });
  const rc = element("input", { id: "adjust-rc", inputMode: "numeric", placeholder: "Disabled", value: saved.rc });
  const tilt = new Values([
    ["Frequency of the square wave", (t) => `${number(t.frequency, 1)} Hz`],
    ["Tilt in one flat part", (t) => `${signed(-t.tilt_percent, 2)}%`],
    ["Remaining RC value of the signal path", (t) => (Math.abs(t.rate) < 0.01 ? "longer than 100 s" : `${microseconds(1 / t.rate)} µs`)],
    ["Difference from the shape of an RC filter", (t) => `${number(t.error_percent, 2)}%`],
  ]);
  const plot = new Plot({ x: { min: 0, max: 20, label: "Time (ms)" }, y: deviationAxis(unit().large, -unit().large), unit: unit().name, xUnit: "ms" });
  const wave = element("div", { className: "diagrams single" }, plot.node);

  function microseconds(seconds) {
    return Math.round(seconds * 1e6).toLocaleString("en-US").replace("-", "−");
  }
  /** Reciprocal value in 1/s of the text in µs. Without a value, the correction is off. */
  const correction = () => {
    const seconds = Number(rc.value.replaceAll("−", "-").replace(/[^\d-]/g, "")) / 1e6;
    const [shortest, longest] = RC_RANGE;
    const isPermitted = !seconds || (Math.abs(seconds) >= shortest && Math.abs(seconds) <= longest);
    rc.setCustomValidity(isPermitted ? "" : "The value must be from 5,000 to 5,000,000 µs, with + or −. Empty: disabled.");
    rc.reportValidity();
    return seconds && isPermitted ? 1 / seconds : 0;
  };
  let square = null;
  let before = null;
  let active = correction();
  rc.onchange = () => {
    if (square && correction() !== active) before = { correction: active, rate: square.rate };
    active = correction();
    save();
    showTilt();
  };
  const save = () => store.set("adjustment", { target: Number(target.value) || 75, rc: rc.value });
  target.onchange = save;

  function showLevel(t) {
    const wanted = (Number(target.value) || 75) * 1e3;
    // The method with the sidebands does not depend on the demodulator, but needs a high frequency.
    const change = 20 * Math.log10(wanted / t.deviation);
    // Only two methods with the same result are a sure result.
    const agrees = t.bessel_deviation !== null && Math.abs(t.bessel_deviation / t.deviation - 1) <= 0.002;
    const isNear = Math.abs(change) <= 0.02;
    levelStatus.className = `status big ${isNear && agrees ? "good" : Math.abs(change) <= 0.2 ? "warning" : "critical"}`;
    levelStatus.textContent = isNear ? (agrees ? "The level is correct" : "The level is probably correct, but not sure")
      : `${change > 0 ? "Increase" : "Decrease"} the output level by ${number(Math.abs(change), 2)} dB (× ${number(10 ** (change / 20), 4)})`;
    const differs = t.bessel_deviation !== null && !agrees;
    levelHelp.textContent = differs ? "The two methods do not agree. There are reflections, a strong adjacent station, or a narrow channel filter. Correct the reception first."
      : t.bessel_deviation === null ? "Use one of the Bessel tones to compare two independent methods." : "The two independent methods agree.";
    level.show(t);
  }

  function showTilt() {
    if (!square) return;
    const next = correctTilt({ correction: active, rate: square.rate }, before);
    const best = permittedTilt(next.correction);
    // Near "off", the range has a gap. The best value can then leave a small tilt.
    const isGood = Math.abs(square.rate) < 0.05 || best === active;
    const isSure = square.error_percent <= 1;
    const isTooStrong = Math.abs(next.correction) > 1.02 / RC_RANGE[0];
    const text = best === 0 ? "Disable the tilt correction" : `Set the RC value to ${microseconds(1 / best)} µs`;
    tiltStatus.className = `status big ${isTooStrong ? "critical" : isGood && isSure ? "good" : "warning"}`;
    tiltStatus.textContent = isTooStrong ? "The tilt is too large for the correction" : isGood ? (isSure ? "The tilt is correct" : "This is the best RC value, but some tilt stays") : text;
    tiltHelp.textContent = isTooStrong ? "The correction ends at 5,000 µs. Find the filter in the signal path, for example a small capacitor, and remove it."
      : square.error_percent > 1 ? "The flat parts do not have the shape of one RC filter. More than one filter, or the frequency control of the exciter, has an effect. The correction can then only be approximate. Use a square wave with a higher frequency."
      : next.isOpposite ? "Your audio processor uses the opposite sign, and the program includes this."
        : isGood ? "There is no better RC value." : "Type the value in the audio processor and also here. Then look at the result, and repeat this if necessary.";
    tilt.show(square);
    const step = 1e3 / square.frequency / square.wave.length;
    const y = square.wave.map(inUnit);
    const flat = inUnit(square.deviation);
    plot.x.max = 1e3 / square.frequency;
    plot.show([{ name: "Square wave", color: "series-1", x0: step / 2, dx: step, y }], { lines: [{ y: flat, name: "Without tilt" }, { y: -flat }] });
  }

  const levelCard = card("1. Output level", levelStatus, levelHelp, level.node,
    field("Wanted deviation (kHz)", target, "75 kHz is 100%."));
  const tiltCard = card("2. Tilt correction", tiltStatus, tiltHelp, wave, tilt.node,
    field("RC value that is active in the audio processor (µs)", rc, "In Stereo Tool: Lows tilt correction (RC), with its sign: ±5,000 to ±5,000,000 µs. Empty: disabled. The program needs this value to calculate the new one."));
  const waiting = (node, text) => { node.className = "status big"; node.textContent = text; };
  function show(t) {
    const isSine = t?.signal === "sine";
    const isSquare = t?.signal === "square";
    signal.textContent = !t ? "Waiting for the first result…" : isSine ? `Sine wave, ${number(t.frequency, 1)} Hz` : isSquare ? `Square wave, ${number(t.frequency, 1)} Hz` : "No test signal";
    signalHelp.textContent = isSine || isSquare ? "" : "Switch on a test tone in the audio processor. During the tone, pilot, RDS and program must be off.";
    // The results of the other test signal stay, but they are not live.
    levelCard.style.opacity = isSquare ? 0.6 : 1;
    tiltCard.style.opacity = isSine ? 0.6 : 1;
    if (isSine) showLevel(t);
    else if (levelStatus.textContent === "") waiting(levelStatus, "Select a Bessel tone, for example 31189.4 Hz");
    if (isSquare) { square = t; showTilt(); } else if (!square) waiting(tiltStatus, "Select a square wave of 30 to 100 Hz");
  }
  show(null);
  return {
    streams: ["tone"],
    node: element("div", { className: "screen" },
      element("p", { className: "status warning", textContent: "The test tones replace your program. Do this with a dummy load, at the lowest power, or when the station is permitted to send tests." }),
      card("Received signal", signal, signalHelp),
      element("form", { className: "settings", onsubmit: (event) => event.preventDefault() }, levelCard, tiltCard)),
    tone: show,
  };
}

/** Free-space calculation of the field strength and the ERP. The antenna factor is for 50 Ω. */
const fieldStrength = (dbuv, mhz, gainDbi) => dbuv + 20 * Math.log10(mhz) - gainDbi - 29.78;
/** Distance in km, gain of the antenna in dBi and additional loss in dB. */
const erpSettings = () => store.get("erp", { km: "", gain: 2.15, loss: 0 });
/** 1 kW ERP from a half-wave dipole gives 106.92 dBµV/m at 1 km. */
const erpFromField = (dbuvPerMetre, km, lossDb) => 10 ** ((dbuvPerMetre - 106.92 + 20 * Math.log10(km) + lossDb) / 10);
const powerText = (kw) => (kw >= 1 ? `${number(kw, 2)} kW` : `${number(kw * 1e3, kw < 0.01 ? 2 : 0)} W`);

/** Problems with their probable causes, comparison with stored results, and the ERP estimate. */
function condition() {
  const TITLES = { reception: "Reception", station: "Station" };
  const list = element("tbody");
  const good = element("p", { className: "big", textContent: "No problem found" });

  /** Name, value of a reading, text, and true if the difference has decibels. */
  const mean = (key) => ({ report }) => report[key]?.mean ?? null;
  const deviation = (hertz) => withUnit(hertz);
  const plain = (unitName, decimals) => (value) => `${number(value, decimals)}${unitName}`;
  const ROWS = [
    ["Input level", (r) => r.dbuv, plain(" dBµV", 1)],
    ["Level minus gain", (r) => (r.report.level_dbfs && r.gain !== null ? r.report.level_dbfs.mean - r.gain : null), plain(" dB", 1)],
    ["Carrier to noise", mean("carrier_to_noise"), plain(" dB", 1)],
    ["Reflections (AM depth)", mean("am_depth"), plain("%", 2)],
    ["Highest peak deviation", (r) => r.report.peak?.maximum ?? null, deviation],
    ["Mean of the peaks", mean("peak"), deviation],
    ["MPX power (mean)", (r) => r.report.mean_power, plain(" dBr", 2)],
    ["Pilot", mean("pilot"), deviation], ["RDS", mean("rds"), deviation],
    ["RDS errors", (r) => (r.report.rds_errors ? 100 * r.report.rds_errors.mean : null), plain("%", 1)],
    ["Carrier offset", mean("carrier_offset"), plain(" Hz", 0)],
    ["Left (RMS)", mean("left"), plain(" dB", 1)], ["Right (RMS)", mean("right"), plain(" dB", 1)],
    ["Correlation of L and R", mean("correlation"), plain("", 2)], ["Loudness", mean("loudness"), plain(" LUFS", 1)],
  ].map(([name, read, text]) => {
    const cells = [0, 1, 2].map(() => element("td", { className: "text", textContent: "–" }));
    return { read, text, cells, node: element("tr", {}, element("th", { textContent: name }), ...cells) };
  });
  const references = element("select", { id: "reading", ariaLabel: "Stored results" });
  references.onchange = () => show();
  const name = element("input", { id: "reading-name", placeholder: "Name, for example Antenna 1", maxLength: 100 });
  const store_ = control(button("Store the values of now", () => { showMessage(null); send({ command: "store_reading", name: name.value.trim() || "Without a name" }); name.value = ""; }));
  control(name);
  const remove = control(button("Delete", () => { if (confirm("Delete these stored results?")) send({ command: "delete_reading", index: Number(references.value) }); }));
  const info = element("p", { className: "muted" });
  let now = null;

  function show() {
    const reference = app.state?.readings[Number(references.value)]; // Undefined without a selection.
    info.textContent = !reference ? "Store the values, change for example the antenna, and look at the difference."
      : `Stored ${reference.time}, ${number(reference.frequency_mhz)} MHz${now && reference.frequency_mhz !== now.frequency_mhz ? ". This is a different station" : ""}`;
    remove.hidden = !reference;
    for (const { read, text, cells } of ROWS) {
      const [a, b] = [now, reference].map((reading) => (reading ? read(reading) : null));
      const texts = [a, b].map((value) => (value === null ? "–" : text(value)));
      const difference = a === null || b === null ? "–" : (a - b > 0 ? "+" : "") + text(a - b);
      [...texts, difference].forEach((value, n) => { cells[n].textContent = value; });
    }
    showErp();
  }

  const saved = erpSettings();
  const inputs = Object.fromEntries([["km", 0.01], ["gain", -40], ["loss", -40]].map(([key, min]) =>
    [key, element("input", { id: `erp-${key}`, type: "number", step: "any", min, value: saved[key], oninput: () => { store.set("erp", values()); showErp(); } })]));
  const known = element("input", { id: "erp-known", type: "number", step: "any", min: 0, placeholder: "kW" });
  const values = () => ({ km: Number(inputs.km.value) || "", gain: Number(inputs.gain.value), loss: Number(inputs.loss.value) });
  const erpText = element("p", { className: "big" });
  const erpHelp = element("p", { className: "muted" });
  const useKnown = button("Calculate the path loss", () => {
    const { km, gain } = values();
    const kw = Number(known.value);
    if (!(kw > 0) || !km || !now?.dbuv) { showMessage("Type the distance and the known ERP. The receiver needs a level calibration."); return; }
    const free = erpFromField(fieldStrength(now.dbuv, now.frequency_mhz, gain), km, 0);
    inputs.loss.value = (10 * Math.log10(kw / free)).toFixed(1);
    store.set("erp", values());
    showErp();
  });
  function showErp() {
    const { km, gain, loss } = values();
    if (now?.dbuv == null) {
      erpText.textContent = "–";
      erpHelp.textContent = "This needs a level calibration of the dongle (screen Calibration).";
      return;
    }
    const strength = fieldStrength(now.dbuv, now.frequency_mhz, gain);
    erpText.textContent = `${km ? `${powerText(erpFromField(strength, km, loss))} · ` : ""}${number(strength)} dBµV/m`;
    erpHelp.textContent = km ? "Estimate only. Buildings, hills, reflections and the direction of the two antennas can change the result by a factor of 10 or more." : "Type the distance to see the ERP.";
  }

  return {
    node: element("div", { className: "screen" },
      card(["Condition of the signal ", element("small", { textContent: "problems of the last 10 s" })], good, element("table", { className: "limits files" }, list),
        element("p", { className: "muted", textContent: "The causes come from fixed rules, thus they are probable, but not sure. Correct the reception first. An empty list is no proof that the station keeps all limits: use the screen Report for this." })),
      card(["Comparison ", element("small", { textContent: "mean values of 5 s" })],
        element("div", { className: "toolbar" }, references, remove, name, store_), info,
        element("div", { className: "wide-table" }, element("table", { className: "list" }, element("thead", {}, element("tr", {}, ...["", "Now", "Stored", "Difference"].map((title) => element("th", { textContent: title })))), element("tbody", {}, ...ROWS.map((row) => row.node))))),
      element("form", { className: "settings", onsubmit: (event) => event.preventDefault() },
        card(["Transmitter power (ERP) ", element("small", { textContent: "estimate from the received level" })], erpText, erpHelp,
          field("Distance (km)", inputs.km, "Between the transmitting antenna and your antenna."),
          field("Gain of your antenna (dBi)", inputs.gain, "A half-wave dipole has 2.15 dBi. The loss of the cable is in Settings. The colors of the bar dBµV in the screen Monitor also use this gain."),
          field("Additional path loss (dB)", inputs.loss, "0 dB is free space, with a direct view between the antennas. Usually, the loss is higher."),
          field("Known ERP (kW)", element("div", { className: "toolbar" }, known, useKnown), "If you know the correct ERP, the program can calculate the path loss. After that, the estimate shows changes of the power.")))),
    condition(findings) {
      good.hidden = findings.length > 0;
      list.replaceChildren(...findings.map((f) => element("tr", {},
        element("td", { className: `status ${f.severity === "problem" ? "critical" : "warning"}`, textContent: TITLES[f.origin] }),
        element("td", { className: "text" }, element("strong", { textContent: f.text }), element("small", { className: "muted", textContent: f.cause })))));
    },
    reading(reading) {
      now = reading;
      show();
    },
    state({ readings, running }) {
      const selected = references.value;
      const isNew = readings.length > references.options.length;
      references.replaceChildren(...readings.map((r, n) => element("option", { value: n, textContent: r.name })));
      references.hidden = !readings.length;
      references.value = isNew || Number(selected) >= readings.length ? String(readings.length - 1) : selected;
      store_.disabled = !running;
      show();
    },
  };
}

const CHECK_RESULTS = {
  pass: ["good", "Pass"], fail: ["critical", "Fail"], not_sure: ["warning", "Not sure"], not_valid: ["critical", "Not valid"],
  not_measured: ["", "No signal"], information: ["", "Information"],
};
const checkResult = (result, tag = "td") => element(tag, { className: `status ${CHECK_RESULTS[result][0]}`, textContent: CHECK_RESULTS[result][1] });

/** Inspection of the station during a fixed time, and the stored reports. */
function inspection() {
  const standard = element("select", { id: "inspection-standard" },
    element("option", { value: "anatel", textContent: "Brazil: ANATEL Ato 8.104/2022" }),
    element("option", { value: "itu", textContent: "ITU-R and IEC 62106" }));
  const minutes = element("input", { id: "inspection-minutes", type: "number", min: 1, max: 60, step: "any", required: true });
  const text = (name) => element("input", { id: `inspection-${name}`, maxLength: 500 });
  const [station, place, operator, notes] = ["station", "place", "operator", "notes"].map(text);
  const begin = element("button", { className: "primary", textContent: "Start the inspection" });
  const form = element("form", { className: "settings" },
    card("New inspection",
      field("Limits", standard, "The report compares each measured value with these limits, and shows the part of the document."),
      field("Time (minutes)", minutes, "ITU-R SM.1268 needs 15 minutes or more. A shorter inspection is only for a quick check. During the inspection, do not change the station or the settings of the receiver."),
      field("Station", station, "Optional. Empty: the list of reports shows the RDS name."),
      field("Measurement location", place, "Optional. For example the address, the antenna and its height."),
      field("Operator", operator, "Optional. The person who measures."),
      field("Notes", notes, "Optional. This text is also in the PDF."),
      element("div", { className: "actions" }, begin)));
  form.onsubmit = (event) => {
    event.preventDefault();
    showMessage(null);
    send({ command: "start_inspection", plan: {
      standard: standard.value, minutes: Number(minutes.value), station: station.value.trim(),
      place: place.value.trim(), operator: operator.value.trim(), notes: notes.value.trim(),
    } });
  };

  const bar = element("progress", { max: 1, value: 0 });
  const time = element("p", { className: "big" });
  const end = button("End now", () => send({ command: "end_inspection" }), "Makes the report with the results until now. It needs one minute or more.");
  const active = card("The inspection operates", time, bar,
    element("p", { className: "muted", textContent: "You can use the other screens. The report comes at the end." }),
    control(element("div", { className: "actions" }, end, button("Cancel", () => send({ command: "cancel_inspection" })))));
  active.hidden = true;

  const list = element("tbody");
  const directory = element("p", { className: "muted path" });
  const detail = element("div", { className: "screen", hidden: true });
  let shown = null;
  let newest;
  const reportName = (id) => app.state.reports.find((entry) => entry.id === id)?.station || "Report";

  const download = (id, kind) => element("a", { href: `/reports/${id}.${kind}`, download: `desvio75_${id}.${kind}`, textContent: kind.toUpperCase() });
  const checks = (title, entries) => card(title, element("table", { className: "limits" },
    element("thead", {}, element("tr", {}, ...["Check", "Measured", "Limit", "Result", "Source"].map((name) => element("th", { textContent: name })))),
    element("tbody", {}, ...entries.map((c) => element("tr", {},
      element("td", { className: "text" }, element("strong", { textContent: c.name }), element("small", { className: "muted", textContent: c.note })),
      element("td", { className: "text", textContent: c.value }),
      element("td", { className: "text", textContent: c.limit }),
      checkResult(c.status),
      element("td", { className: "text muted", textContent: c.source }))))));

  async function show(id) {
    shown = id;
    const answer = await fetch(`/reports/${id}.json`);
    if (!answer.ok) { showMessage("The program cannot read this report."); return; }
    const report = await answer.json();
    if (shown !== id) return;
    const { assessment, conditions, plan } = report;
    detail.replaceChildren(
      card([`${reportName(id)}, ${conditions.frequency_mhz} MHz `, element("small", { textContent: [report.started, plan.place].filter(Boolean).join(", ") })],
        element("div", { className: "toolbar" }, checkResult(assessment.verdict, "strong"), download(id, "pdf"), download(id, "json"),
          button("Close", () => { shown = null; detail.hidden = true; }))),
      checks("Quality of the reception", assessment.reception),
      checks("Station", assessment.station));
    detail.firstChild.querySelector(".status").classList.add("big");
    detail.hidden = false;
    detail.scrollIntoView({ block: "start" });
  }

  function remove({ id, frequency_mhz: mhz, started }) {
    if (!confirm(`Delete the report of ${mhz} MHz, ${started}?`)) return;
    if (shown === id) detail.hidden = true;
    send({ command: "delete_report", id });
  }

  control(form);
  return {
    node: element("div", { className: "screen" }, active, form, detail,
      card("Reports", element("table", { className: "limits files" },
        element("thead", {}, element("tr", {}, ...["Start", "Frequency", "Station", "Limits", "Result", "Files", ""].map((name) => element("th", { textContent: name })))),
        list), directory)),
    state({ plan, reports, reports_directory: path }) {
      if (!form.contains(document.activeElement)) {
        Object.entries({ standard, minutes, station, place, operator, notes }).forEach(([name, input]) => { input.value = plan[name]; });
      }
      directory.textContent = `${reports.length ? "" : "There are no reports. "}${path ? `Directory: ${path}` : ""}`;
      list.replaceChildren(...reports.map((entry) => element("tr", {},
        element("td", { className: "text", textContent: entry.started }),
        element("td", { className: "text", textContent: `${entry.frequency_mhz} MHz` }),
        element("td", { className: "text", textContent: entry.station || "–" }),
        element("td", { className: "text", textContent: entry.standard }),
        checkResult(entry.verdict),
        element("td", { className: "text links" }, download(entry.id, "pdf"), download(entry.id, "json")),
        element("td", { className: "text links" }, button("Show", () => show(entry.id)), control(button("Delete", () => remove(entry)))))));
      // Show a report that comes while this screen is open.
      const id = reports[0]?.id ?? "";
      if (newest !== undefined && id > newest) show(id);
      newest = id;
    },
    report({ inspection: progress }) {
      active.hidden = !progress;
      form.hidden = Boolean(progress);
      if (!progress) return;
      bar.value = progress.seconds / progress.total;
      time.textContent = `${duration(progress.seconds)} of ${duration(progress.total)}`;
      end.disabled = progress.seconds < 60;
    },
  };
}

const SCREENS = { Monitor: monitor, Overview: overview, Spectrum: spectrum, Scope: scope, Mask: mask, Statistics: statistics, Report: inspection, Scan: scan, Logger: logger, Alarms: alarms, Adjustment: adjustment, Recorder: recorder, Condition: condition, RDS: rds, Audio: audio, Receiver: receiver, Dongle: dongle, Calibration: calibration, Remote: remote, Settings: settings };

/** Screens that have no use for a person who can only look. */
const CHANGING_SCREENS = ["Scan", "Logger", "Recorder", "Dongle", "Calibration", "Remote", "Settings"];
const screenNames = () => Object.keys(SCREENS).filter((name) => app.canChange || !CHANGING_SCREENS.includes(name));

function openScreen(name) {
  app.screenName = screenNames().includes(name) ? name : "Monitor";
  document.querySelector("dialog")?.remove();
  if (store.get("screen") !== app.screenName) store.set("screen", app.screenName);
  app.screen = SCREENS[app.screenName]();
  byId("tabs").replaceChildren(...screenNames().map((title) => {
    const tab = button(title, () => openScreen(title));
    tab.role = "tab";
    tab.ariaSelected = String(title === app.screenName);
    tab.tabIndex = title === app.screenName ? 0 : -1;
    return tab;
  }));
  byId("screen").replaceChildren(app.screen.node);
  byId("screen").scrollTop = 0;
  if (app.state) app.screen.state?.(app.state, true);
  if (app.report) app.screen.report?.(app.report);
  app.screen.history?.(app.history);
  if (app.findings) app.screen.condition?.(app.findings);
  if (app.reading) app.screen.reading?.(app.reading);
  subscribe();
}

/** The arrow keys change between the tabs. */
byId("tabs").addEventListener("keydown", (event) => {
  const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
  if (!step) return;
  event.preventDefault();
  const names = screenNames();
  openScreen(names.at((names.indexOf(app.screenName) + step) % names.length));
  byId("tabs").querySelector('[aria-selected="true"]').focus();
});

/** Uses the stored data, which come with the first state of the program. */
function startScreen() {
  // Earlier versions kept the data in the browser.
  if (Object.keys(app.state.preferences).length === 0) {
    for (const key of ["favorites", "theme", "expert", "spectrum", "history"]) {
      const value = localStorage.getItem(key);
      if (value !== null) store.set(key, JSON.parse(value));
      localStorage.removeItem(key);
    }
  }
  document.documentElement.dataset.theme = store.get("theme", "dark");
  openScreen(store.get("screen", "Monitor"));
}

startHeader();
checkProgram();
