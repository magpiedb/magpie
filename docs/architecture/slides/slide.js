// The frame of every slide (header, proof strip), the connectors and the layout checks.
// A slide is <div id="slide" data-n data-title data-subtitle> with <main>, and two JSON scripts:
//   #proof  [{"v": value, "s": source, "d": html}]          the dark strip at the bottom
//   #edges  [{"from", "to", "fs", "ts", "label", ...}]       arrows between elements of <main>
// generate.mjs waits for body[data-ready] and then reads window.__qa().

const SOURCE = "magpiedb/magpie · main 11797c61 · v0.2.1";
const TOTAL = "09";
const TONES = {
  ink: "#334155", cobalt: "#2563EB", emerald: "#059669", violet: "#7C3AED",
  cyan: "#0891B2", amber: "#D97706", rose: "#E11D48", slate: "#94A3B8",
};

const $ = (s, root = document) => root.querySelector(s);
const json = (id) => {
  const el = document.getElementById(id);
  return el ? JSON.parse(el.textContent) : [];
};

function frame() {
  const slide = $("#slide");
  const header = document.createElement("header");
  header.className = "top";
  header.innerHTML = `
    <div class="titles">
      <div class="eyebrow"><span class="mark"></span>Magpie Architecture<span class="sep">·</span>${slide.dataset.n} / ${TOTAL}</div>
      <h1>${slide.dataset.title}</h1>
      <div class="sub">${slide.dataset.subtitle}</div>
    </div>
    <div class="legend">
      <div class="row">
        <span class="key on"><i></i>Default ON</span>
        <span class="key opt"><i></i>Optional · OFF</span>
        <span class="key fence"><i></i>Crash / fence boundary</span>
      </div>
      <div class="src">${SOURCE}</div>
    </div>`;
  slide.prepend(header);

  const footer = document.createElement("footer");
  footer.className = "proof";
  footer.innerHTML = json("proof")
    .map((f) => `<div class="fact"><div class="fv">${f.v}<span class="fs">${f.s}</span></div><div class="fd">${f.d}</div></div>`)
    .join("");
  slide.append(footer);
}

// ---------- connectors ----------

function box(el, origin) {
  const r = el.getBoundingClientRect();
  return { l: r.left - origin.left, t: r.top - origin.top, r: r.right - origin.left, b: r.bottom - origin.top, w: r.width, h: r.height };
}

const horizontal = (side) => side === "l" || side === "r";

function port(b, side, f) {
  switch (side) {
    case "l": return [b.l, b.t + b.h * f];
    case "r": return [b.r, b.t + b.h * f];
    case "t": return [b.l + b.w * f, b.t];
    default: return [b.l + b.w * f, b.b];
  }
}

// Where on its side an edge leaves and arrives: the middle of the overlap of the two boxes when they face each
// other, so that a connector between neighbours is one straight line.
function fractions(e, a, b) {
  let ff = e.ft ?? 0.5, tf = e.tt ?? 0.5;
  if (e.ft === undefined && e.tt === undefined && horizontal(e.fs) === horizontal(e.ts) && !e.mid) {
    const [lo, hi] = horizontal(e.fs) ? [Math.max(a.t, b.t), Math.min(a.b, b.b)] : [Math.max(a.l, b.l), Math.min(a.r, b.r)];
    if (hi - lo > 12) {
      const m = (lo + hi) / 2;
      ff = horizontal(e.fs) ? (m - a.t) / a.h : (m - a.l) / a.w;
      tf = horizontal(e.ts) ? (m - b.t) / b.h : (m - b.l) / b.w;
    }
  }
  return [ff, tf];
}

function route(e, a, b) {
  const [ff, tf] = fractions(e, a, b);
  const p = port(a, e.fs, ff), q = port(b, e.ts, tf);
  if (e.via) return [p, ...e.via.map(([x, y]) => [x ?? p[0], y ?? q[1]]), q];
  const mid = e.mid ?? 0.5;
  if (horizontal(e.fs) && horizontal(e.ts)) {
    if (Math.abs(p[1] - q[1]) < 1) return [p, q];
    const x = typeof e.midX === "number" ? e.midX : p[0] + (q[0] - p[0]) * mid;
    return [p, [x, p[1]], [x, q[1]], q];
  }
  if (!horizontal(e.fs) && !horizontal(e.ts)) {
    if (Math.abs(p[0] - q[0]) < 1) return [p, q];
    const y = typeof e.midY === "number" ? e.midY : p[1] + (q[1] - p[1]) * mid;
    return [p, [p[0], y], [q[0], y], q];
  }
  return horizontal(e.fs) ? [p, [q[0], p[1]], q] : [p, [p[0], q[1]], q];
}

function rounded(pts, radius = 9) {
  let d = `M ${pts[0][0]} ${pts[0][1]}`;
  for (let i = 1; i < pts.length - 1; i++) {
    const [px, py] = pts[i - 1], [x, y] = pts[i], [nx, ny] = pts[i + 1];
    const lin = Math.hypot(x - px, y - py), lout = Math.hypot(nx - x, ny - y);
    const r = Math.min(radius, lin / 2, lout / 2);
    const ax = x - ((x - px) / lin) * r, ay = y - ((y - py) / lin) * r;
    const bx = x + ((nx - x) / lout) * r, by = y + ((ny - y) / lout) * r;
    d += ` L ${ax} ${ay} Q ${x} ${y} ${bx} ${by}`;
  }
  const last = pts[pts.length - 1];
  return d + ` L ${last[0]} ${last[1]}`;
}

function wires() {
  const main = $("main");
  const origin = main.getBoundingClientRect();
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.id = "wires";
  svg.setAttribute("width", origin.width);
  svg.setAttribute("height", origin.height);
  const defs = document.createElementNS(NS, "defs");
  for (const [name, color] of Object.entries(TONES)) {
    defs.insertAdjacentHTML("beforeend",
      `<marker id="head-${name}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" markerUnits="userSpaceOnUse" orient="auto-start-reverse">` +
      `<path d="M 0 0.6 L 9.6 5 L 0 9.4 L 2.2 5 z" fill="${color}"/></marker>`);
  }
  svg.append(defs);
  main.append(svg);

  const drawn = [];
  for (const e of json("edges")) {
    const from = $(e.from), to = $(e.to);
    if (!from || !to) throw new Error(`edge ${e.from} -> ${e.to}: no such element`);
    // fromEdge / toEdge: leave or arrive at the side of a container, at the height (or width) of the element
    const edge = (b, sel) => {
      if (!sel) return b;
      const o = box($(sel), origin);
      return { ...b, l: o.l, r: o.r, w: o.r - o.l };
    };
    const pts = route(e, edge(box(from, origin), e.fromEdge), edge(box(to, origin), e.toEdge));
    // stop short of the target so the arrowhead does not touch its border
    const gap = e.head === false ? 0 : 3;
    const [lx, ly] = pts[pts.length - 2], [ex, ey] = pts[pts.length - 1];
    const len = Math.hypot(ex - lx, ey - ly) || 1;
    pts[pts.length - 1] = [ex - ((ex - lx) / len) * gap, ey - ((ey - ly) / len) * gap];

    const tone = e.tone || "ink";
    const path = document.createElementNS(NS, "path");
    path.setAttribute("d", rounded(pts));
    path.setAttribute("fill", "none");
    path.setAttribute("stroke", TONES[tone]);
    path.setAttribute("stroke-width", e.width || 1.75);
    path.setAttribute("stroke-linecap", "round");
    path.setAttribute("stroke-linejoin", "round");
    if (e.dashed) path.setAttribute("stroke-dasharray", "6 5");
    if (e.head !== false) path.setAttribute("marker-end", `url(#head-${tone})`);
    if (e.both) path.setAttribute("marker-start", `url(#head-${tone})`);
    svg.append(path);

    if (!e.both) {
      const dot = document.createElementNS(NS, "circle");
      dot.setAttribute("cx", pts[0][0]);
      dot.setAttribute("cy", pts[0][1]);
      dot.setAttribute("r", 3.2);
      dot.setAttribute("fill", "#fff");
      dot.setAttribute("stroke", TONES[tone]);
      dot.setAttribute("stroke-width", 1.75);
      svg.append(dot);
    }

    let label = null;
    if (e.label) {
      const at = path.getPointAtLength(path.getTotalLength() * (e.lp ?? 0.5));
      label = document.createElement("div");
      label.className = "edge-label";
      label.innerHTML = e.label;
      label.style.left = `${at.x + (e.lx || 0)}px`;
      label.style.top = `${at.y + (e.ly || 0)}px`;
      label.style.borderColor = e.tone && e.tone !== "ink" ? TONES[tone] + "55" : "";
      label.style.color = e.tone && e.tone !== "ink" ? TONES[tone] : "";
      main.append(label);
    }
    drawn.push({ e, path, label, from, to });
  }
  return drawn;
}

// ---------- layout checks ----------

const meets = (a, b, pad = 0) => a.left < b.right - pad && b.left < a.right - pad && a.top < b.bottom - pad && b.top < a.bottom - pad;
const name = (el) => el.id ? `#${el.id}` : `${el.tagName.toLowerCase()}.${[...el.classList].join(".")} "${el.textContent.trim().slice(0, 40)}"`;

function qa(drawn) {
  const problems = [];
  const slide = $("#slide").getBoundingClientRect();
  const main = $("main");
  const inner = main.getBoundingClientRect();

  for (const el of document.querySelectorAll("#slide *")) {
    if (el.closest("svg")) continue;
    const cs = getComputedStyle(el);
    if (cs.display === "inline" || el.clientWidth === 0) continue;
    if (el.scrollWidth > el.clientWidth + 1 || (el.scrollHeight > el.clientHeight + 1 && cs.overflowY !== "visible")) {
      problems.push(`text overflows its box: ${name(el)} (${el.scrollWidth}x${el.scrollHeight} in ${el.clientWidth}x${el.clientHeight})`);
    }
  }
  if (main.scrollHeight > main.clientHeight + 1) problems.push(`main is too tall: ${main.scrollHeight} > ${main.clientHeight}`);

  const boxes = [...main.querySelectorAll(".card, .zone, .edge-label, .tag, .pill")];
  for (const el of boxes) {
    const r = el.getBoundingClientRect();
    if (r.left < inner.left || r.right > inner.right || r.top < inner.top || r.bottom > inner.bottom) {
      problems.push(`outside the diagram area: ${name(el)}`);
    }
  }

  const titles = $(".titles").getBoundingClientRect(), legend = $(".legend").getBoundingClientRect();
  if (titles.right > legend.left - 16) problems.push("the title runs into the legend");
  if (titles.bottom > $("header.top").getBoundingClientRect().bottom) problems.push("the title is taller than the header");

  const cards = [...main.querySelectorAll(".card")];
  for (let i = 0; i < cards.length; i++) {
    for (let j = i + 1; j < cards.length; j++) {
      if (cards[i].contains(cards[j]) || cards[j].contains(cards[i])) continue;
      if (meets(cards[i].getBoundingClientRect(), cards[j].getBoundingClientRect())) problems.push(`cards overlap: ${name(cards[i])} and ${name(cards[j])}`);
    }
  }

  const labels = drawn.filter((d) => d.label);
  for (const d of labels) {
    const r = d.label.getBoundingClientRect();
    for (const c of cards) if (meets(r, c.getBoundingClientRect(), -4)) problems.push(`edge label on a card: "${d.e.label}" on ${name(c)}`);
    for (const o of labels) if (o !== d && meets(r, o.label.getBoundingClientRect(), -2)) problems.push(`edge labels overlap: "${d.e.label}"`);
  }

  // A connector may touch only its own two ends (and what holds them).
  for (const d of drawn) {
    const total = d.path.getTotalLength();
    const own = (c) => c.contains(d.from) || c.contains(d.to) || d.from.contains(c) || d.to.contains(c);
    const hit = new Set();
    for (let s = 6; s < total - 6; s += 3) {
      const p = d.path.getPointAtLength(s);
      const x = p.x + inner.left, y = p.y + inner.top;
      for (const c of cards) {
        if (own(c) || hit.has(c)) continue;
        const r = c.getBoundingClientRect();
        if (x > r.left + 1 && x < r.right - 1 && y > r.top + 1 && y < r.bottom - 1) hit.add(c);
      }
    }
    for (const c of hit) problems.push(`connector ${d.e.from} -> ${d.e.to} crosses ${name(c)}`);
  }
  if (slide.width !== 1920 || slide.height !== 1080) problems.push(`slide is ${slide.width}x${slide.height}`);
  // A font that is not installed falls back: then its text is as wide as the fallback's.
  const ctx = document.createElement("canvas").getContext("2d");
  const width = (font) => ((ctx.font = font), ctx.measureText("Magpie wal/ 0123456789 mmmlli").width);
  for (const [font, fallback] of [["Inter", "serif"], ["JetBrains Mono", "serif"]]) {
    if (width(`40px "${font}", ${fallback}`) === width(`40px ${fallback}`)) problems.push(`font not installed: ${font}`);
  }
  return problems;
}

(async () => {
  frame();
  await document.fonts.ready;
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  let drawn = [];
  try {
    drawn = wires();
    window.__qa = () => qa(drawn);
  } catch (err) {
    window.__qa = () => [String(err)];
  }
  document.body.dataset.ready = "1";
})();
