// The landing page's scene: five agents exchange context, session records and tasks
// through Igris. Everything travels through the hub, never from agent to agent,
// because that is how Igris works. Written into the SVG #scene-svg.
(function () {
  "use strict";
  var svg = document.getElementById("scene-svg");
  if (!svg) return;
  var stage = document.getElementById("scene");
  var tip = document.getElementById("scene-tip");
  var term = document.getElementById("scene-term");
  var tabs = Array.prototype.slice.call(document.querySelectorAll(".scene-tabs button"));
  var reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var NS = "http://www.w3.org/2000/svg";
  var MONO = "ui-monospace, 'Cascadia Code', Consolas, monospace";
  var DIM = "#3A2E24";
  var C = { ctx: "#F0A640", rec: "#EFE3CF", task: "#7FC8A9", deny: "#E5604D" };

  function el(name, attrs, parent) {
    var node = document.createElementNS(NS, name);
    for (var k in attrs) node.setAttribute(k, attrs[k]);
    (parent || svg).appendChild(node);
    return node;
  }
  function text(parent, x, y, value, size, fill, weight) {
    var t = el("text", { x: x, y: y, "text-anchor": "middle", fill: fill, "font-family": MONO, "font-size": size, "font-weight": weight || 400 }, parent);
    t.textContent = value;
    return t;
  }

  // 7x7 icons, the same drawings as the page's own icons.
  var ICONS = {
    ctx: ["#####..", "#...##.", "#.+..#.", "#.+++#.", "#.....#", "#.+++.#", "#######"],
    rec: [".#####.", "#.....#", "#.+++.#", "#.....#", "#.++..#", "#.....#", ".#####."],
    task: ["...#...", "..###..", ".#####.", "#######", "#..+..#", "#.+++.#", "#######"],
    deny: [".#####.", "#.....#", "#.+.+.#", "#..+..#", "#.+.+.#", ".#...#.", "..###.."]
  };
  function icon(name, parent, x, y, size) {
    var g = el("g", {}, parent);
    ICONS[name].forEach(function (row, j) {
      for (var i = 0; i < row.length; i++) {
        if (row[i] === ".") continue;
        el("rect", { x: x + i * size, y: y + j * size, width: size, height: size, fill: row[i] === "+" ? "#15110E" : C[name], opacity: row[i] === "+" ? 0.55 : 1 }, g);
      }
    });
    return g;
  }
  function iconHtml(name) {
    var out = '<svg class="pixel-icon" viewBox="0 0 7 7" aria-hidden="true">';
    ICONS[name].forEach(function (row, j) {
      for (var i = 0; i < row.length; i++) {
        if (row[i] !== ".") out += '<rect x="' + i + '" y="' + j + '" width="1" height="1" fill="' + (row[i] === "+" ? "#15110E" : C[name]) + '"/>';
      }
    });
    return out + "</svg>";
  }

  // Our own pixel characters, one head piece per harness, never their logos.
  var BODY = ["...####...", "..#o##o#..", "..######..", "...#--#...", "..######..", ".#.####.#.", "...#..#..."];
  var HATS = {
    claude: ["....##....", "...#..#...", ".........."],
    codex: ["..######..", "..#....#..", ".........."],
    hermes: [".#......#.", "..#....#..", ".........."],
    opencode: ["...#..#...", "....##....", ".........."],
    antigravity: ["....#.....", "...###....", "....#....."]
  };
  var NAMES = { claude: "Claude Code", codex: "Codex", hermes: "Hermes", opencode: "OpenCode", antigravity: "Antigravity", mini: "mini PC", server: "server" };
  var ACCENT = { claude: "#F0A640", codex: "#7FC8A9", hermes: "#C9A0DC", opencode: "#8FB8E8", antigravity: "#E8C86A" };

  // Wide for desktops, tall for phones: the characters keep their size, the layout changes.
  var LAYOUTS = {
    wide: { vb: [960, 470], px: 7, hub: { x: 400, y: 168, w: 160, h: 100 },
      agents: { claude: [150, 70], codex: [810, 70], hermes: [150, 300], opencode: [810, 300], antigravity: [480, 10] },
      machines: { mini: [320, 400], server: [540, 400] } },
    tall: { vb: [400, 680], px: 6, hub: { x: 120, y: 290, w: 160, h: 96 },
      agents: { antigravity: [200, 10], claude: [80, 140], codex: [320, 140], hermes: [80, 430], opencode: [320, 430] },
      machines: { mini: [30, 600], server: [250, 600] } }
  };
  function layoutFor() { return window.innerWidth < 760 ? LAYOUTS.tall : LAYOUTS.wide; }

  var L, hubC, hubRect, stamp, nodes = {}, wires = {}, status = {};

  function build() {
    L = layoutFor();
    while (svg.firstChild) svg.removeChild(svg.firstChild);
    svg.setAttribute("viewBox", "0 0 " + L.vb[0] + " " + L.vb[1]);
    var H = L.hub;
    hubC = { x: H.x + H.w / 2, y: H.y + H.h / 2 };
    nodes = {}; wires = {};
    var wireLayer = el("g", {});
    Object.keys(L.agents).forEach(function (k) {
      var p = L.agents[k];
      nodes[k] = { x: p[0], y: p[1], agent: true };
      wires[k] = el("line", { "class": "scene-wire", x1: p[0], y1: p[1] + 40, x2: hubC.x, y2: hubC.y, stroke: DIM, "stroke-width": 2, "stroke-dasharray": "4 6" }, wireLayer);
    });
    Object.keys(L.machines).forEach(function (k) {
      var p = L.machines[k];
      nodes[k] = { x: p[0], y: p[1], agent: false };
      wires[k] = el("line", { "class": "scene-wire", x1: p[0] + 60, y1: p[1], x2: hubC.x, y2: H.y + H.h, stroke: DIM, "stroke-width": 2, "stroke-dasharray": "4 6" }, wireLayer);
    });

    var hub = el("g", {});
    el("rect", { x: H.x + 6, y: H.y + 6, width: H.w, height: H.h, fill: "#0B0806" }, hub);
    hubRect = el("rect", { x: H.x, y: H.y, width: H.w, height: H.h, fill: "#2A201A", stroke: "#F0A640", "stroke-width": 3 }, hub);
    el("rect", { x: H.x + 10, y: H.y + 10, width: 9, height: 9, fill: "#F0A640" }, hub);
    el("rect", { x: H.x + H.w - 19, y: H.y + 10, width: 9, height: 9, fill: "#F0A640" }, hub);
    text(hub, hubC.x, hubC.y + 4, "igris", 30, "#EFE3CF", 700);
    ["ctx", "rec", "task", "deny"].forEach(function (n, i) { icon(n, hub, hubC.x - 44 + i * 24, hubC.y + 18, 2); });
    stamp = el("g", { opacity: 0 });
    el("rect", { x: hubC.x - 50, y: H.y - 34, width: 100, height: 28, fill: "#15110E", stroke: C.deny, "stroke-width": 3 }, stamp);
    icon("deny", stamp, hubC.x - 42, H.y - 27, 2);
    text(stamp, hubC.x + 8, H.y - 14, "DENY", 15, C.deny, 700);

    Object.keys(nodes).forEach(function (k) { nodes[k].agent ? agent(k) : machine(k); say(k, status[k] || (nodes[k].agent ? "idle" : "")); });
  }

  function agent(k) {
    var a = nodes[k], s = L.px, w = 10 * s;
    var g = el("g", { "class": "scene-agent", tabindex: 0, role: "button", "aria-label": NAMES[k] });
    el("rect", { "class": "scene-halo", x: a.x - w / 2 - 10, y: a.y - 6, width: w + 20, height: 10 * s + 40, fill: "rgba(240,166,64,.08)", stroke: ACCENT[k], "stroke-width": 2, "stroke-dasharray": "3 3" }, g);
    el("rect", { x: a.x - w / 2 - 10, y: a.y - 6, width: w + 20, height: 10 * s + 40, fill: "transparent" }, g);
    HATS[k].concat(BODY).forEach(function (row, j) {
      for (var i = 0; i < row.length; i++) {
        var c = row[i];
        if (c === ".") continue;
        el("rect", { x: a.x - w / 2 + i * s, y: a.y + j * s, width: s, height: s, fill: c === "#" ? "#EFE3CF" : c === "o" ? ACCENT[k] : "#15110E" }, g);
      }
    });
    text(g, a.x, a.y + 10 * s + 16, NAMES[k], 14, "#EFE3CF");
    a.bubble = text(g, a.x, a.y + 10 * s + 32, "", 12, "#A8957D");
    a.group = g;
    function on() { focus(k); tipAt(g, '<div class="scene-tip-head">' + NAMES[k] + "</div>" + status[k] + '<div class="scene-tip-muted">connected through MCP and hooks</div>'); }
    function off() { focus(null); hideTip(); }
    g.addEventListener("mouseenter", on);
    g.addEventListener("mouseleave", off);
    g.addEventListener("focus", on);
    g.addEventListener("blur", off);
    g.addEventListener("click", function (e) { e.stopPropagation(); g.classList.contains("on") ? off() : on(); });
  }

  function machine(k) {
    var m = nodes[k], g = el("g", {});
    el("rect", { x: m.x + 5, y: m.y + 5, width: 120, height: 48, fill: "#0B0806" }, g);
    el("rect", { x: m.x, y: m.y, width: 120, height: 48, fill: "#2A201A", stroke: DIM, "stroke-width": 2 }, g);
    m.leds = [0, 1, 2].map(function (i) { return el("rect", { x: m.x + 10, y: m.y + 10 + i * 11, width: 7, height: 7, fill: DIM }, g); });
    text(g, m.x + 68, m.y + 29, NAMES[k], 13, "#EFE3CF");
    m.bubble = text(g, m.x + 60, m.y + 68, "", 12, "#A8957D");
  }

  function focus(k) {
    svg.classList.toggle("dim", !!k);
    Object.keys(nodes).forEach(function (n) {
      if (nodes[n].group) nodes[n].group.classList.toggle("on", n === k);
      wires[n].classList.toggle("lit", n === k);
      wires[n].setAttribute("stroke", n === k ? (ACCENT[n] || "#F0A640") : DIM);
    });
  }
  document.addEventListener("click", function () { focus(null); hideTip(); });

  function anchor(k) { var n = nodes[k]; return n.agent ? { x: n.x, y: n.y + 40 } : { x: n.x + 60, y: n.y }; }
  function say(k, value) {
    status[k] = value;
    var n = nodes[k];
    if (!n) return;
    n.bubble.textContent = value;
    if (n.leds) n.leds.forEach(function (led, i) {
      led.setAttribute("fill", value.indexOf("running") >= 0 ? (i === 0 ? C.task : C.ctx) : value.indexOf("done") >= 0 ? C.task : DIM);
    });
  }

  // The tooltip sits above what it describes and points at it.
  function tipAt(node, html) {
    var r = node.getBoundingClientRect(), s = stage.getBoundingClientRect();
    tip.innerHTML = html;
    tip.style.left = Math.max(130, Math.min(r.left - s.left + r.width / 2, s.width - 130)) + "px";
    tip.style.top = r.top - s.top + "px";
    tip.classList.add("show");
  }
  function hideTip() { tip.classList.remove("show"); paused = false; }

  var paused = false, run = 0;
  function frame(fn) { window.requestAnimationFrame(fn); }
  function sleep(ms) {
    return new Promise(function (resolve) {
      var left = ms, last = performance.now();
      (function tick(now) { if (!paused) left -= now - last; last = now; left <= 0 ? resolve() : frame(tick); })(last);
    });
  }
  function move(p, from, to, ms) {
    return new Promise(function (resolve) {
      var t = 0, last = performance.now();
      (function step(now) {
        if (!paused) t += (now - last) / ms;
        last = now;
        var k = Math.min(t, 1), e = k < 0.5 ? 2 * k * k : 1 - Math.pow(-2 * k + 2, 2) / 2;
        p.setAttribute("transform", "translate(" + (from.x + (to.x - from.x) * e - 11) + "," + (from.y + (to.y - from.y) * e - 11) + ")");
        k < 1 ? frame(step) : resolve();
      })(last);
    });
  }
  function packet(kind, label) {
    var p = el("g", { "class": "scene-packet" });
    el("rect", { x: -3, y: -3, width: 28, height: 28, fill: "#15110E", stroke: C[kind], "stroke-width": 2 }, p);
    icon(kind, p, 1, 1, 3);
    var html = '<div class="scene-tip-head">' + iconHtml(kind) + label.title + "</div>" + label.body;
    p.addEventListener("mouseenter", function () { paused = true; tipAt(p, html); });
    p.addEventListener("mouseleave", hideTip);
    return p;
  }
  function light(k, kind, on) { if (wires[k]) wires[k].setAttribute("stroke", on ? C[kind] : DIM); }
  function flash(kind) { hubRect.setAttribute("stroke", C[kind]); setTimeout(function () { hubRect.setAttribute("stroke", "#F0A640"); }, 300); }
  var TRAVEL = reduced ? 10 : 950;

  function send(from, to, kind, label, my) {
    var p = packet(kind, label);
    light(from, kind, true);
    return move(p, anchor(from), hubC, TRAVEL).then(function () {
      light(from, kind, false);
      if (my !== run) return;
      flash(kind);
      return sleep(reduced ? 0 : 250).then(function () {
        if (!to) return;
        light(to, kind, true);
        return move(p, hubC, anchor(to), TRAVEL).then(function () { light(to, kind, false); });
      });
    }).then(function () { p.remove(); });
  }
  function bounce(from, label, my) {
    var p = packet("deny", label);
    light(from, "deny", true);
    return move(p, anchor(from), hubC, TRAVEL).then(function () {
      if (my !== run) return;
      stamp.setAttribute("opacity", 1);
      hubRect.setAttribute("stroke", C.deny);
      return sleep(reduced ? 0 : 800).then(function () { return move(p, hubC, anchor(from), TRAVEL); });
    }).then(function () {
      p.remove();
      light(from, "deny", false);
      stamp.setAttribute("opacity", 0);
      hubRect.setAttribute("stroke", "#F0A640");
    });
  }
  function type(command, comment, my) {
    function done() {
      term.textContent = command;
      if (comment) { var c = document.createElement("span"); c.className = "scene-comment"; c.textContent = " # " + comment; term.appendChild(c); }
    }
    if (reduced) { done(); return Promise.resolve(); }
    var full = command + (comment ? " # " + comment : ""), i = 0;
    return new Promise(function (resolve) {
      (function next() {
        if (my !== run) return resolve();
        i += 1;
        term.textContent = full.slice(0, i);
        if (i >= full.length) { done(); return resolve(); }
        sleep(16).then(next);
      })();
    });
  }
  function reset() { Object.keys(nodes).forEach(function (k) { say(k, nodes[k].agent ? "idle" : ""); }); }

  // The scenarios, in the order of the page's tabs.
  var SCENES = [
    function (my) {
      say("claude", "writing the parser");
      return type("igris record update", "goals, decisions, next steps", my)
        .then(function () { return sleep(500); })
        .then(function () { say("claude", "session ended"); return send("claude", null, "rec", { title: "session record", body: "goal: CSV import<br>decided: stream rows<br>next: write the tests" }, my); })
        .then(function () { say("codex", "starting"); return type("codex", "reads the record at session start", my); })
        .then(function () { return send("claude", "codex", "rec", { title: "session record to Codex", body: "next: write the tests" }, my); })
        .then(function () { say("codex", "writing the tests"); });
    },
    function (my) {
      say("claude", "splitting the work");
      return type('igris task spawn --node auto --model kimi "..."', "three times", my).then(function () {
        return Promise.all([
          send("claude", "hermes", "task", { title: "task to Hermes", body: "fix the lint warnings<br>in its own worktree" }, my),
          sleep(300).then(function () { return send("claude", "opencode", "task", { title: "task to OpenCode", body: "update the docs" }, my); }),
          sleep(600).then(function () { return send("claude", "server", "task", { title: "task to the server", body: "harness: codex, model: kimi<br>run the slow test suite" }, my); })
        ]);
      }).then(function () {
        say("hermes", "working"); say("opencode", "working"); say("server", "codex running");
        return sleep(1500);
      }).then(function () {
        say("hermes", "done"); say("opencode", "done"); say("server", "done");
        return type("igris task list", "3 done, 0 failed", my);
      });
    },
    function (my) {
      say("antigravity", "new session");
      return type("agy", "the session hook asks Igris for context", my)
        .then(function () { return send("antigravity", null, "ctx", { title: "context request", body: "project: igris" }, my); })
        .then(function () { return send("hermes", "antigravity", "ctx", { title: "project context", body: "AGENTS.md, your rules<br>docs, last session: Hermes" }, my); })
        .then(function () { say("antigravity", "knows the project"); });
    },
    function (my) {
      say("opencode", "reading files");
      return type("read .env", "before each tool, the hook asks Igris", my)
        .then(function () { return bounce("opencode", { title: "read .env", body: "blocked: secret-like path<br>rule: deny" }, my); })
        .then(function () { say("opencode", "blocked: .env"); return type("deny", "the harness keeps its own rules", my); });
    }
  ];

  var auto = !reduced, current = 0;
  function start(i) {
    var my = ++run;
    current = i;
    Array.prototype.slice.call(svg.querySelectorAll(".scene-packet")).forEach(function (p) { p.remove(); });
    stamp.setAttribute("opacity", 0);
    hubRect.setAttribute("stroke", "#F0A640");
    tabs.forEach(function (tab, j) { tab.setAttribute("aria-selected", i === j ? "true" : "false"); tab.querySelector(".scene-bar").style.width = "0"; });
    reset();
    var bar = tabs[i].querySelector(".scene-bar"), t0 = performance.now();
    if (!reduced) (function progress() { if (my !== run) return; bar.style.width = Math.min(100, (performance.now() - t0) / 90) + "%"; frame(progress); })();
    SCENES[i](my).then(function () { return sleep(2400); }).then(function () {
      if (auto && my === run) start((i + 1) % SCENES.length);
    });
  }
  tabs.forEach(function (tab, i) {
    tab.addEventListener("click", function (e) { e.stopPropagation(); auto = false; start(i); });
  });

  build();
  start(0);
  var mode = L;
  window.addEventListener("resize", function () {
    if (layoutFor() !== mode) { build(); mode = L; start(current); }
  });
})();
