// Diagrams on a canvas: lines, ranges, columns, a waterfall and a vector display.

const FONT = "12px system-ui, 'Segoe UI', sans-serif";
const MARGIN = { left: 52, right: 14, top: 10, bottom: 34 };

/** Value of a color from the style sheet. */
export const color = (name) =>
  getComputedStyle(document.documentElement).getPropertyValue(`--${name}`).trim();

/** Creates an HTML element. Texts are never interpreted as HTML. */
export function element(tag, properties = {}, ...children) {
  const node = Object.assign(document.createElement(tag), properties);
  node.append(...children);
  return node;
}

/** Round values for an axis. */
function ticks(min, max, count) {
  const raw = (max - min) / count;
  const power = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((f) => f * power).find((s) => s >= raw * 0.999);
  const result = [];
  for (let n = Math.ceil(min / step - 1e-9); n * step <= max + step * 1e-9; n++) {
    result.push(Number((n * step).toPrecision(10)));
  }
  return result;
}

/** A canvas that always has the size of its parent. */
class Surface {
  constructor() {
    this.canvas = element("canvas");
    this.node = element("div", { className: "plot" }, this.canvas);
    this.context = this.canvas.getContext("2d");
    new ResizeObserver(() => this.resize()).observe(this.node);
  }

  resize() {
    const ratio = devicePixelRatio;
    this.width = this.node.clientWidth;
    this.height = this.node.clientHeight;
    this.canvas.width = Math.round(this.width * ratio);
    this.canvas.height = Math.round(this.height * ratio);
    this.context.setTransform(ratio, 0, 0, ratio, 0, 0);
    this.draw();
  }
}

/**
 * Diagram with two axes.
 *
 * `x` and `y` have the values min, max, label and, if necessary, `log` and `format`. A series has
 * the values name, color, x0, dx and y, or low and high for a range. `columns` shows a histogram.
 */
export class Plot extends Surface {
  constructor({ x, y, unit = "", xUnit = "", markers = false }) {
    super();
    Object.assign(this, { x, y, unit, xUnit, series: [], lines: [], outline: null });
    this.tip = element("div", { className: "tip", hidden: true });
    this.markerText = element("div", { className: "tip markers", hidden: true });
    this.node.append(this.tip, this.markerText);
    this.markers = [];
    this.canvas.addEventListener("pointermove", (event) => {
      this.pointer = event.offsetX;
      this.draw();
    });
    this.canvas.addEventListener("pointerleave", () => {
      this.pointer = null;
      this.draw();
    });
    if (markers) {
      this.canvas.title = "Click: set two markers. Double click: remove them.";
      this.canvas.addEventListener("click", (event) => {
        this.markers = [...this.markers, this.valueAt(event.offsetX)].slice(-2);
        this.draw();
      });
      this.canvas.addEventListener("dblclick", () => {
        this.markers = [];
        this.draw();
      });
    }
  }

  get plotWidth() { return this.width - MARGIN.left - MARGIN.right; }
  get plotHeight() { return this.height - MARGIN.top - MARGIN.bottom; }

  xOf(value) {
    return MARGIN.left + ((value - this.x.min) / (this.x.max - this.x.min)) * this.plotWidth;
  }

  valueAt(pixel) {
    const part = Math.max(0, Math.min(1, (pixel - MARGIN.left) / this.plotWidth));
    return this.x.min + part * (this.x.max - this.x.min);
  }

  yOf(value) {
    const scale = this.y.log ? (v) => Math.log10(Math.max(v, this.y.min / 10)) : (v) => v;
    const [min, max] = [scale(this.y.min), scale(this.y.max)];
    return MARGIN.top + (1 - (scale(value) - min) / (max - min)) * this.plotHeight;
  }

  /** Replaces the curves. */
  show(series, { lines = this.lines, outline = this.outline } = {}) {
    Object.assign(this, { series, lines, outline });
    this.draw();
  }

  draw() {
    if (!this.width || this.plotWidth <= 0 || this.plotHeight <= 0) return;
    const c = this.context;
    c.clearRect(0, 0, this.width, this.height);
    c.font = FONT;
    this.drawAxes(c);
    c.save();
    c.beginPath();
    c.rect(MARGIN.left, MARGIN.top, this.plotWidth, this.plotHeight);
    c.clip();
    this.lines.forEach((line) => this.drawLimit(c, line));
    this.series.forEach((series) => this.drawSeries(c, series));
    if (this.outline) this.drawOutline(c, this.outline);
    c.restore();
    this.drawLimitNames(c);
    this.drawReadings(c);
  }

  drawAxes(c) {
    const format = (axis, value) => (axis.format ? axis.format(value) : String(value));
    c.strokeStyle = color("grid");
    c.fillStyle = color("muted");
    c.lineWidth = 1;
    c.textAlign = "center";
    c.textBaseline = "top";
    for (const value of ticks(this.x.min, this.x.max, Math.max(2, this.plotWidth / 90))) {
      const x = Math.round(this.xOf(value)) + 0.5;
      this.stroke(c, [[x, MARGIN.top], [x, MARGIN.top + this.plotHeight]]);
      c.fillText(format(this.x, value), x, MARGIN.top + this.plotHeight + 4);
    }
    c.textAlign = "right";
    c.textBaseline = "middle";
    const yTicks = this.y.log
      ? ticks(Math.log10(this.y.min), Math.log10(this.y.max), 8)
          .filter(Number.isInteger).map((power) => 10 ** power)
      : ticks(this.y.min, this.y.max, Math.max(2, this.plotHeight / 45));
    for (const value of yTicks) {
      const y = Math.round(this.yOf(value)) + 0.5;
      this.stroke(c, [[MARGIN.left, y], [MARGIN.left + this.plotWidth, y]]);
      c.fillText(format(this.y, value), MARGIN.left - 6, y);
    }
    c.textAlign = "center";
    c.textBaseline = "bottom";
    c.fillText(this.x.label, MARGIN.left + this.plotWidth / 2, this.height);
    c.save();
    c.translate(0, MARGIN.top + this.plotHeight / 2);
    c.rotate(-Math.PI / 2);
    c.textBaseline = "top";
    c.fillText(this.y.label, 0, 0);
    c.restore();
  }

  stroke(c, points) {
    c.beginPath();
    points.forEach(([x, y], n) => (n ? c.lineTo(x, y) : c.moveTo(x, y)));
    c.stroke();
  }

  drawLimit(c, { x, y }) {
    c.save();
    c.strokeStyle = color("muted");
    c.lineWidth = 1.5;
    c.setLineDash([6, 4]);
    const [right, bottom] = [MARGIN.left + this.plotWidth, MARGIN.top + this.plotHeight];
    if (x === undefined) this.stroke(c, [[MARGIN.left, this.yOf(y)], [right, this.yOf(y)]]);
    else this.stroke(c, [[this.xOf(x), MARGIN.top], [this.xOf(x), bottom]]);
    c.restore();
  }

  drawLimitNames(c) {
    c.fillStyle = color("muted");
    for (const { x, y, name } of this.lines.filter((line) => line.name)) {
      c.textAlign = x === undefined ? "right" : "left";
      c.textBaseline = x === undefined ? "bottom" : "top";
      if (x === undefined) c.fillText(name, MARGIN.left + this.plotWidth - 4, this.yOf(y) - 2);
      else c.fillText(name, this.xOf(x) + 4, MARGIN.top + 2);
    }
  }

  drawOutline(c, points) {
    c.save();
    c.strokeStyle = color("muted");
    c.lineWidth = 1.5;
    c.setLineDash([6, 4]);
    this.stroke(c, points.map(([x, y]) => [this.xOf(x), this.yOf(y)]));
    c.restore();
  }

  drawSeries(c, series) {
    const fill = color(series.color);
    if (series.columns) {
      const width = Math.max(1, (series.dx / (this.x.max - this.x.min)) * this.plotWidth - 2);
      const base = this.yOf(this.y.min);
      c.fillStyle = fill;
      series.y.forEach((value, n) => {
        if (value <= 0) return;
        const y = this.yOf(value);
        c.fillStyle = series.alarm?.(series.x0 + n * series.dx) ? color("critical") : fill;
        c.beginPath();
        c.roundRect(this.xOf(series.x0 + n * series.dx) + 1, y, width, base - y, [3, 3, 0, 0]);
        c.fill();
      });
      return;
    }
    const [low, high] = series.low ? [series.low, series.high] : [series.y, series.y];
    c.strokeStyle = fill;
    c.lineWidth = series.thin ? 1 : 1.75;
    c.lineJoin = "round";
    c.globalAlpha = series.alpha ?? 1;
    // If there are more values than pixels, each pixel shows the full range of its values.
    const perPixel = this.x.max === this.x.min ? 1
      : (this.x.max - this.x.min) / series.dx / this.plotWidth;
    c.beginPath();
    let open = false;
    const group = Math.max(1, Math.floor(perPixel));
    for (let n = 0; n < high.length; n += group) {
      let [min, max] = [Infinity, -Infinity];
      for (let k = n; k < Math.min(n + group, high.length); k++) {
        if (low[k] === null || Number.isNaN(low[k])) continue;
        min = Math.min(min, low[k]);
        max = Math.max(max, high[k]);
      }
      if (min > max) { open = false; continue; }
      const position = series.xs ? series.xs[n] : series.x0 + n * series.dx;
      const x = this.xOf(position);
      if (open) c.lineTo(x, this.yOf(max)); else c.moveTo(x, this.yOf(max));
      if (max - min > 0) c.lineTo(x, this.yOf(min));
      open = true;
    }
    c.stroke();
    c.globalAlpha = 1;
  }

  /** Value of a series near a position. */
  read(series, x) {
    if (series.xs) {
      if (!series.xs.length) return undefined;
      const index = series.xs.findIndex((value) => value >= x);
      return (series.y)[index < 0 ? series.xs.length - 1 : index];
    }
    const index = series.columns ? Math.floor((x - series.x0) / series.dx)
      : Math.round((x - series.x0) / series.dx);
    return (series.y ?? series.high)[index];
  }

  drawReadings(c) {
    const readings = this.series.filter((series) => !series.silent);
    const text = (x) => {
      const value = (series) => {
        const y = this.read(series, x);
        const shown = !Number.isFinite(y) ? "–" : this.formatValue(y);
        return `${series.name}: ${shown} ${this.unit}`;
      };
      return [`${this.formatX(x)} ${this.xUnit}`, ...readings.map(value)];
    };
    const vertical = (x) => this.stroke(c, [
      [this.xOf(x), MARGIN.top], [this.xOf(x), MARGIN.top + this.plotHeight]]);
    c.strokeStyle = color("text");
    c.lineWidth = 1;
    this.markers.forEach((x, n) => {
      vertical(x);
      c.fillStyle = color("text");
      c.textAlign = this.xOf(x) > this.width - 60 ? "right" : "left";
      c.textBaseline = "top";
      c.fillText(n ? " B" : " A", this.xOf(x), MARGIN.top + 2 + 14 * n);
    });
    this.showMarkers(readings.at(-1));
    this.tip.hidden = this.pointer == null || !readings.length;
    if (this.tip.hidden) return;
    const x = this.valueAt(this.pointer);
    vertical(x);
    this.tip.textContent = text(x).join("\n");
    const right = this.pointer > this.width / 2;
    this.tip.style.left = right ? `${MARGIN.left + 8}px` : "auto";
    this.tip.style.right = right ? "auto" : `${MARGIN.right + 8}px`;
    this.tip.style.top = `${MARGIN.top + 8}px`;
  }

  /** Values of the markers for the main series, and their difference. */
  showMarkers(series) {
    this.markerText.hidden = !this.markers.length || !series;
    if (this.markerText.hidden) return;
    const pair = (x, y) => `${this.formatX(x)} ${this.xUnit}, ${this.formatValue(y)} ${this.unit}`;
    const lines = this.markers.map((x, n) => `${n ? "B" : "A"}: ${pair(x, this.read(series, x) ?? NaN)}`);
    if (this.markers.length === 2) {
      const [a, b] = this.markers;
      lines.push(`B − A: ${pair(b - a, this.read(series, b) - this.read(series, a))}`);
    }
    this.markerText.textContent = lines.join("   ");
  }

  formatX(value) {
    const decimals = Math.max(0, 3 - Math.floor(Math.log10(this.x.max - this.x.min)));
    return value.toFixed(Math.min(decimals, 4));
  }

  formatValue(value) {
    return this.y.log || Math.abs(value) < 0.01 && value !== 0
      ? value.toPrecision(2) : value.toFixed(2);
  }
}

/** Spectrum over time. The newest line is at the top. */
export class Waterfall extends Surface {
  constructor() {
    super();
    this.range = [-100, 0];
    this.node.style.minHeight = "130px";
  }

  draw() {
    this.image = null;
    this.context.fillStyle = color("surface");
    this.context.fillRect(0, 0, this.width, this.height);
  }

  /** Colors from the background to the lightest or darkest step of one hue. */
  palette() {
    const dark = document.documentElement.dataset.theme === "dark";
    const steps = dark
      ? ["#191919", "#0e3d7e", "#1757ac", "#257de0", "#6aabf1", "#cce3fd"]
      : ["#ffffff", "#cce3fd", "#6aabf1", "#257de0", "#1757ac", "#0e3d7e"];
    const rgb = steps.map((s) => [1, 3, 5].map((n) => parseInt(s.slice(n, n + 2), 16)));
    return Array.from({ length: 256 }, (_, n) => {
      const position = (n / 255) * (rgb.length - 1);
      const index = Math.min(rgb.length - 2, Math.floor(position));
      const part = position - index;
      return rgb[index].map((v, c) => v + part * (rgb[index + 1][c] - v));
    });
  }

  add(values) {
    const left = Math.round(MARGIN.left * devicePixelRatio);
    const width = Math.round(this.plotPixels());
    if (!this.width || width <= 0) return;
    const c = this.context;
    if (!this.image) {
      this.image = c.createImageData(width, 1);
      this.colors = this.palette();
    }
    const [min, max] = this.range;
    for (let x = 0; x < width; x++) {
      const start = Math.floor((x / width) * values.length);
      const end = Math.max(start + 1, Math.floor(((x + 1) / width) * values.length));
      let value = -Infinity;
      // Outside the range of the receiver, there is no value.
      for (let n = start; n < end; n++) if (values[n] > value) value = values[n];
      const level = Math.max(0, Math.min(255, Math.round(((value - min) / (max - min)) * 255)));
      this.image.data.set([...this.colors[level], 255], 4 * x);
    }
    c.save();
    c.setTransform(1, 0, 0, 1, 0, 0);
    c.drawImage(this.canvas, 0, 1);
    c.putImageData(this.image, left, 0);
    c.restore();
  }

  plotPixels() {
    return (this.width - MARGIN.left - MARGIN.right) * devicePixelRatio;
  }
}

/** L and R as a cloud of points. A mono signal is a vertical line. */
export class VectorScope extends Surface {
  constructor() {
    super();
    this.points = [];
    this.gain = 1;
    this.node.classList.add("square");
  }

  show(points) {
    this.points = points;
    this.draw();
  }

  draw() {
    if (!this.width) return;
    const c = this.context;
    c.clearRect(0, 0, this.width, this.height);
    const size = Math.min(this.width, this.height);
    const [x0, y0, radius] = [this.width / 2, this.height / 2, size / 2 - 18];
    c.strokeStyle = color("grid");
    c.lineWidth = 1;
    for (const [dx, dy] of [[1, 0], [0, 1], [0.707, 0.707], [0.707, -0.707]]) {
      c.beginPath();
      c.moveTo(x0 - dx * radius, y0 - dy * radius);
      c.lineTo(x0 + dx * radius, y0 + dy * radius);
      c.stroke();
    }
    c.fillStyle = color("muted");
    c.font = FONT;
    c.textAlign = "center";
    c.textBaseline = "middle";
    c.fillText("L", x0 - 0.76 * radius, y0 - 0.76 * radius);
    c.fillText("R", x0 + 0.76 * radius, y0 - 0.76 * radius);
    c.fillText("Mono", x0, y0 - radius - 9);
    c.fillStyle = color("series-1");
    c.globalAlpha = 0.6;
    for (let n = 0; n < this.points.length; n += 2) {
      const [left, right] = [this.points[n] * this.gain, this.points[n + 1] * this.gain];
      const x = x0 + (right - left) * 0.707 * radius;
      const y = y0 - (right + left) * 0.707 * radius;
      c.fillRect(x - 0.75, y - 0.75, 1.5, 1.5);
    }
    c.globalAlpha = 1;
  }
}
