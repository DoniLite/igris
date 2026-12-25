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
  var C = { ctx: "#F0A640", rec: "#EFE3CF", task: "#7FC8A9", deny: "#E5604D", kit: "#C9A0DC", key: "#E8C86A" };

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
    deny: [".#####.", "#.....#", "#.+.+.#", "#..+..#", "#.+.+.#", ".#...#.", "..###.."],
    kit: ["..###..", "###.###", "#######", "#..+..#", "#.+++.#", "#..+..#", "#######"],
    key: [".###...", "#...#..", "#.+.#..", "#...#..", ".####..", "...####", "...#.##"]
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
    a.halo = el("rect", { "class": "scene-halo", fill: "rgba(240,166,64,.08)", stroke: ACCENT[k], "stroke-width": 2, "stroke-dasharray": "3 3" }, g);
    a.hit = el("rect", { fill: "transparent" }, g);
    a.body = el("g", {}, g);
    HATS[k].concat(BODY).forEach(function (row, j) {
      for (var i = 0; i < row.length; i++) {
        var c = row[i];
        if (c === ".") continue;
        el("rect", { x: a.x - w / 2 + i * s, y: a.y + j * s, width: s, height: s, fill: c === "#" ? "#EFE3CF" : c === "o" ? ACCENT[k] : "#15110E" }, a.body);
      }
    });
    text(a.body, a.x, a.y + 10 * s + 16, NAMES[k], 14, "#EFE3CF");
    a.bubble = text(a.body, a.x, a.y + 10 * s + 32, "", 12, "#A8957D");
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

  // The frame around an agent follows its name and its status, whatever their length.
  function fit(a) {
    var b = a.body.getBBox(), box = { x: b.x - 10, y: b.y - 8, width: b.width + 20, height: b.height + 14 };
    for (var key in box) { a.halo.setAttribute(key, box[key]); a.hit.setAttribute(key, box[key]); }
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
    if (n.body) fit(n);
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

  // Paused while a packet is hovered, and while the scene is off screen.
  var paused = false, offscreen = false, run = 0;
  function frame(fn) { window.requestAnimationFrame(fn); }
  function sleep(ms) {
    return new Promise(function (resolve) {
      var left = ms, last = performance.now();
      (function tick(now) { if (!paused && !offscreen) left -= now - last; last = now; left <= 0 ? resolve() : frame(tick); })(last);
    });
  }
  function move(p, from, to, ms) {
    return new Promise(function (resolve) {
      var t = 0, last = performance.now();
      (function step(now) {
        if (!paused && !offscreen) t += (now - last) / ms;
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

  // The rows under "What it does": a small looping scene each, played while on screen.
  var ART = {
    rec: { agents: [["claude", 60, 28], ["codex", 300, 28]], hub: [180, 92], legs: [["claude", "hub", "rec"], ["hub", "codex", "rec"]], caption: "Codex picks up Claude's record" },
    task: { agents: [["claude", 44, 46]], hub: [150, 92], boxes: [["worktree", 262, 16], ["mini PC", 262, 66], ["server", 262, 116]],
      legs: [["claude", "hub", "task"], ["hub", "worktree", "task", 0], ["hub", "mini PC", "task", 150], ["hub", "server", "task", 300]], caption: "one task each, in parallel" },
    ctx: { agents: [["antigravity", 280, 40]], hub: [100, 92], legs: [["hub", "antigravity", "ctx"]], caption: "a new session gets the project" },
    deny: { agents: [["opencode", 70, 40]], hub: [250, 92], legs: [["opencode", "hub", "deny"], ["stamp"], ["hub", "opencode", "deny"]], caption: "read .env: denied" },
    kit: { hub: [90, 92], boxes: [["mini PC", 256, 30], ["server", 256, 104]], legs: [["hub", "mini PC", "kit", 0], ["hub", "server", "kit", 200]], caption: "the same kit on every machine" },
    key: { boxes: [["model", 262, 52]], legs: [["keyloop"]], caption: "the key never leaves the machine" }
  };

  function drawArt(holder, kind) {
    var spec = ART[kind];
    if (!spec) return;
    var s = document.createElementNS(NS, "svg");
    s.setAttribute("viewBox", "0 0 360 170");
    s.setAttribute("aria-hidden", "true");
    holder.innerHTML = "";
    holder.appendChild(s);
    var at = {}, px = 4;
    if (spec.hub) {
      var hx = spec.hub[0], hy = spec.hub[1];
      el("rect", { x: hx - 40 + 4, y: hy - 22 + 4, width: 80, height: 44, fill: "#0B0806" }, s);
      el("rect", { x: hx - 40, y: hy - 22, width: 80, height: 44, fill: "#2A201A", stroke: "#F0A640", "stroke-width": 2 }, s);
      text(s, hx, hy + 6, "igris", 17, "#EFE3CF", 700);
      if (kind === "kit") icon("kit", s, hx - 7, hy - 40, 2);
      at.hub = { x: hx, y: hy };
    }
    (spec.agents || []).forEach(function (a) {
      var k = a[0], x = a[1], y = a[2], w = 10 * px;
      HATS[k].concat(BODY).forEach(function (row, j) {
        for (var i = 0; i < row.length; i++) {
          var c = row[i];
          if (c === ".") continue;
          el("rect", { x: x - w / 2 + i * px, y: y + j * px, width: px, height: px, fill: c === "#" ? "#EFE3CF" : c === "o" ? ACCENT[k] : "#15110E" }, s);
        }
      });
      text(s, x, y + 10 * px + 14, NAMES[k], 11, "#EFE3CF");
      at[k] = { x: x, y: y + 22 };
    });
    (spec.boxes || []).forEach(function (b) {
      var w = b[3] || 84;
      el("rect", { x: b[1] + 3, y: b[2] + 3, width: w, height: 30, fill: "#0B0806" }, s);
      el("rect", { x: b[1], y: b[2], width: w, height: 30, fill: "#2A201A", stroke: DIM, "stroke-width": 2 }, s);
      text(s, b[1] + w / 2, b[2] + 19, b[0], 11, "#EFE3CF");
      at[b[0]] = { x: b[1] + w / 2, y: b[2] + 15 };
    });
    if (kind === "key") {
      el("rect", { x: 23, y: 33, width: 180, height: 78, fill: "#0B0806" }, s);
      el("rect", { x: 20, y: 30, width: 180, height: 78, fill: "#2A201A", stroke: DIM, "stroke-width": 2 }, s);
      text(s, 110, 48, "this machine", 11, "#EFE3CF");
      el("rect", { x: 118, y: 62, width: 68, height: 22, fill: "#15110E", stroke: DIM, "stroke-width": 1 }, s);
      text(s, 152, 77, "kit run", 10, "#A8957D");
      el("line", { x1: 204, y1: 67, x2: 258, y2: 67, stroke: DIM, "stroke-width": 2, "stroke-dasharray": "4 5" }, s);
      el("path", { d: "M224 59 l14 16 M238 59 l-14 16", stroke: C.deny, "stroke-width": 3 }, s);
    }
    var stampG = null;
    if (kind === "deny") {
      stampG = el("g", { opacity: 0 }, s);
      el("rect", { x: at.hub.x - 34, y: at.hub.y - 52, width: 68, height: 22, fill: "#15110E", stroke: C.deny, "stroke-width": 2 }, stampG);
      text(stampG, at.hub.x, at.hub.y - 36, "DENY", 13, C.deny, 700);
    }
    text(s, 180, 164, spec.caption, 11, "#A8957D");

    spec.legs.forEach(function (leg) {
      var a = at[leg[0]], b = at[leg[1]];
      if (!a || !b) return;
      var line = el("line", { x1: a.x, y1: a.y, x2: b.x, y2: b.y, stroke: DIM, "stroke-width": 2, "stroke-dasharray": "4 5" }, s);
      s.insertBefore(line, s.firstChild);
    });
    function pkt(k) { var g = el("g", { opacity: 0 }, s); el("rect", { x: -2, y: -2, width: 18, height: 18, fill: "#15110E", stroke: C[k], "stroke-width": 2 }, g); icon(k, g, 0.5, 0.5, 2); return g; }
    function place(g, p) { g.setAttribute("transform", "translate(" + (p.x - 7) + "," + (p.y - 7) + ")"); }
    var packets = spec.legs.map(function (leg) { return leg.length > 2 ? pkt(leg[2]) : null; });
    var keyPkt = kind === "key" ? pkt("key") : null;
    var LEG = 900, CYCLE = spec.legs.length * LEG + 1200;

    function draw(now) {
      var t = now % CYCLE;
      spec.legs.forEach(function (leg, i) {
        var g = packets[i];
        if (leg[0] === "stamp") { stampG.setAttribute("opacity", t > i * LEG && t < (i + 1) * LEG ? 1 : 0); return; }
        if (leg[0] === "keyloop") {
          var k = (t % 1800) / 1800, from = { x: 48, y: 73 }, to = { x: 104, y: 73 };
          var e = k < 0.5 ? k * 2 : 2 - k * 2;
          place(keyPkt, { x: from.x + (to.x - from.x) * e, y: 73 });
          keyPkt.setAttribute("opacity", 1);
          return;
        }
        var start = (leg[3] !== undefined ? LEG : i * LEG) + (leg[3] || 0), local = (t - start) / LEG;
        if (local < 0 || local > 1) { g.setAttribute("opacity", 0); return; }
        var a = at[leg[0]], b = at[leg[1]], e2 = local < 0.5 ? 2 * local * local : 1 - Math.pow(-2 * local + 2, 2) / 2;
        place(g, { x: a.x + (b.x - a.x) * e2, y: a.y + (b.y - a.y) * e2 });
        g.setAttribute("opacity", 1);
      });
    }
    if (reduced) {
      spec.legs.forEach(function (leg, i) {
        if (leg[0] === "stamp") { stampG.setAttribute("opacity", 1); return; }
        if (leg[0] === "keyloop") { place(keyPkt, { x: 76, y: 73 }); keyPkt.setAttribute("opacity", 1); return; }
        if (i > 0 && packets[i - 1] && leg[0] !== "hub") return;
        var a = at[leg[0]], b = at[leg[1]];
        place(packets[i], { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });
        packets[i].setAttribute("opacity", 1);
      });
      return;
    }
    arts.push({ holder: holder, draw: draw });
  }
  var arts = [];
  Array.prototype.slice.call(document.querySelectorAll(".feature-art[data-art]")).forEach(function (holder) { drawArt(holder, holder.getAttribute("data-art")); });
  // One loop for all rows; only the ones on screen are drawn.
  (function loop(now) {
    var sr = stage.getBoundingClientRect();
    offscreen = sr.bottom < 0 || sr.top > window.innerHeight;
    arts.forEach(function (art) {
      var r = art.holder.getBoundingClientRect();
      if (r.bottom > 0 && r.top < window.innerHeight) art.draw(now);
    });
    frame(loop);
  })(performance.now());

  build();
  start(0);
  var mode = L;
  window.addEventListener("resize", function () {
    if (layoutFor() !== mode) { build(); mode = L; start(current); }
  });
})();
