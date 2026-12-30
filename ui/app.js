// Tela do Horus-control - feito por Brendo/Pocoyo. Conversa com o lado Rust (src/ui.rs) por invoke() e eventos.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const SVGNS = "http://www.w3.org/2000/svg";

const MODES = [
  ["Vai e volta", "Um mouse e um teclado controlam os dois PCs, passando pelas bordas dos monitores."],
  ["Receber mouse 2", "Este PC tem o monitor; o mouse de outro PC aparece aqui como segundo cursor."],
  ["Enviar mouse 2", "Este PC tem o mouse; ele controla o segundo cursor do PC que recebe."],
  ["2 mouses neste PC", "Dois mouses ligados a este PC, cada um com seu cursor. Não usa rede."],
  ["2 cursores nos 2 PCs", "Cada PC mostra o cursor do outro. Segure uma tecla para o seu mouse mexer o cursor do outro."],
];
const MODE_ICONS = [
  '<svg viewBox="0 0 24 24"><rect x="2.5" y="3.5" width="7.5" height="10.5" rx="1.6"/><rect x="14" y="3.5" width="7.5" height="10.5" rx="1.6"/><path d="M9 19h6M10.8 17.2 9 19l1.8 1.8M13.2 17.2 15 19l-1.8 1.8"/></svg>',
  '<svg viewBox="0 0 24 24"><rect x="2.5" y="4" width="15" height="11" rx="1.8"/><path d="M7 19h6M10 15v4"/><path d="M17 10.5 21.6 14l-2.2.4 1 2-1.1.5-1-2-1.5 1.5V10.5Z"/></svg>',
  '<svg viewBox="0 0 24 24"><rect x="2.5" y="6.5" width="14" height="11" rx="1.8"/><path d="M7 21h5M9.5 17.5V21"/><path d="M13.5 8.5h7M18 6l2.5 2.5L18 11"/></svg>',
  '<svg viewBox="0 0 24 24"><path d="M3.5 3.2 11.2 8.5l-3.1.7 1.6 3.3-1.5.7-1.6-3.3-2.9 2.3V3.2Z"/><path d="M12.3 11.2 20 16.5l-3.1.7 1.6 3.3-1.5.7-1.6-3.3-2.9 2.3v-9Z"/></svg>',
  '<svg viewBox="0 0 24 24"><rect x="2" y="3.5" width="8.5" height="11" rx="1.6"/><rect x="13.5" y="9" width="8.5" height="11" rx="1.6"/><path d="M4.6 6.4 8.2 8.6l-1.6.4.8 1.6-.8.4-.8-1.6-1.2 1V6.4Z"/><path d="M16.1 11.9l3.6 2.2-1.6.4.8 1.6-.8.4-.8-1.6-1.2 1v-4Z"/></svg>',
];
const HK_ROWS = ["Voltar ao PC de origem", "Alternar entre os PCs", "Sair do programa", "Ligar/desligar envio (enviar mouse 2)", "Segurar: mexer o cursor do outro", "Travar a borda"];
const START_HINT = "Escolha o outro PC na lista ou clique em Iniciar nos dois.";
const HK_ORDER = [0, 1, 5, 2, 3, 4]; // ordem na tela

let cfg, defaults, version = "", running = false, capture = null, upd = "idle";
let myName = "";       // nome deste PC na rede
let locked = false;    // borda travada (quem sabe e o motor)
let linked = false;    // pareado com o outro PC agora
let follow = false;    // volta sozinho ao ultimo PC enquanto nao houver conexao
let downAt = 0;        // desde quando esta sem conexao
let myIp = null;       // IP deste PC na rede
let linux = false;     // no Linux este PC so recebe (modo vai e volta)
let own = [];          // monitores deste PC: [x, y, w, h]
let fromNet = false;   // a lista do outro PC veio pela conexao
let st = { kind: "idle", title: "Parado", detail: START_HINT };

// ---------- estado e configuracao
function save() { invoke("save_cfg", { cfg }); }
// o usuario mexeu na arrumacao: o motor so aceita arrumacao nova quando este contador sobe
function saveLayout() { cfg.rev = (cfg.rev || 0) + 1; save(); }

function setStatus(kind, title, detail) {
  st = { kind, title, detail };
  const box = $("c-status");
  box.classList.remove("idle", "ok", "ctl", "wait", "err");
  box.classList.add(kind);
  if (typeof refreshPeers === "function" && cfg) refreshPeers();
  $("s-title").textContent = title;
  $("s-detail").textContent = detail;
  $("t-state").textContent = title;
  $("state").title = detail;
  $("t-dot").className = "dot " + kind;
}

function log(line, cls) {
  const el = $("log");
  const d = document.createElement("div");
  d.textContent = line;
  if (cls) d.className = cls;
  else if (line.startsWith("[erro]")) d.className = "err";
  else if (line.startsWith("[aviso]")) d.className = "warn";
  el.appendChild(d);
  while (el.childElementCount > 300) el.firstChild.remove();
  el.scrollTop = el.scrollHeight;
}

// ---------- monitores (mesma conta do motor: src/engine.rs, auto_layout)
const R = (m) => ({ l: m[0], t: m[1], r: m[0] + m[2], b: m[1] + m[3] });
function bbox(list) {
  const rs = list.map(R);
  return { l: Math.min(...rs.map((r) => r.l)), t: Math.min(...rs.map((r) => r.t)), r: Math.max(...rs.map((r) => r.r)), b: Math.max(...rs.map((r) => r.b)) };
}
function remoteList() { return cfg.remote.length ? cfg.remote : [[0, 0, 1920, 1080]]; }
function autoLayout(side) {
  const o = bbox(own), r = bbox(remoteList());
  return [[o.l - r.r, o.t - r.t], [o.r - r.l, o.t - r.t], [o.l - r.l, o.t - r.b], [o.l - r.l, o.b - r.t]][side];
}
function layout() { return cfg.layout || autoLayout(cfg.side); }
function placed(off) { return remoteList().map((m) => [m[0] + off[0], m[1] + off[1], m[2], m[3]]); }
const overlaps = (a, b) => a.l < b.r && a.r > b.l && a.t < b.b && a.b > b.t;

// Encosta o bloco do outro PC no deste, mexendo o minimo (como a tela de Video do Windows).
function snap(off) {
  const rem = placed(off).map(R), mine = own.map(R);
  if (mine.some((o) => rem.some((r) => !overlaps(o, r) && (o.r === r.l || o.l === r.r || o.b === r.t || o.t === r.b) &&
      (o.r === r.l || o.l === r.r ? o.t < r.b && o.b > r.t : o.l < r.r && o.r > r.l)))
      && !mine.some((o) => rem.some((r) => overlaps(o, r)))) return off;
  let best = null;
  for (const o of mine) for (const r of rem) {
    const tries = [[o.r - r.l, 0, "h"], [o.l - r.r, 0, "h"], [0, o.b - r.t, "v"], [0, o.t - r.b, "v"]];
    for (let [dx, dy, ax] of tries) {
      // precisa encostar de verdade (um pedaco da borda em comum)
      const need = 120;
      if (ax === "h") {
        if (r.b + dy <= o.t + need) dy += o.t + need - (r.b + dy);
        if (r.t + dy >= o.b - need) dy -= r.t + dy - (o.b - need);
      } else {
        if (r.r + dx <= o.l + need) dx += o.l + need - (r.r + dx);
        if (r.l + dx >= o.r - need) dx -= r.l + dx - (o.r - need);
      }
      const moved = rem.map((x) => ({ l: x.l + dx, t: x.t + dy, r: x.r + dx, b: x.b + dy }));
      if (moved.some((x) => mine.some((m) => overlaps(x, m)))) continue;
      const cost = Math.abs(dx) + Math.abs(dy);
      if (!best || cost < best.cost) best = { cost, dx, dy, ax };
    }
  }
  if (!best) return autoLayout(cfg.side);
  let res = [off[0] + best.dx, off[1] + best.dy];
  // alinha topos/esquerdas quando ficam quase iguais
  const o = bbox(own), g = bbox(placed(res)), tol = Math.max(o.r - o.l, o.b - o.t) * 0.03;
  if (best.ax === "h") {
    if (Math.abs(g.t - o.t) < tol) res[1] += o.t - g.t;
    else if (Math.abs(g.b - o.b) < tol) res[1] += o.b - g.b;
  } else {
    if (Math.abs(g.l - o.l) < tol) res[0] += o.l - g.l;
    else if (Math.abs(g.r - o.r) < tol) res[0] += o.r - g.r;
  }
  return res;
}

function sideOf(off) {
  const o = bbox(own), g = bbox(placed(off));
  const dx = (g.l + g.r - o.l - o.r) / 2, dy = (g.t + g.b - o.t - o.b) / 2;
  return Math.abs(dx) >= Math.abs(dy) ? (dx > 0 ? 1 : 0) : (dy > 0 ? 3 : 2);
}

let view = null; // escala da tela de monitores (fica parada enquanto arrasta)

function drawMonitors(dragOff) {
  const svg = $("canvas");
  const off = dragOff || layout();
  const rem = placed(off);
  if (!dragOff || !view) {
    const all = bbox(own.concat(rem));
    const w = all.r - all.l, h = all.b - all.t, pad = Math.max(w, h) * 0.12;
    view = { x: all.l - pad, y: all.t - pad, w: w + pad * 2, h: h + pad * 2 };
  }
  svg.setAttribute("viewBox", `${view.x} ${view.y} ${view.w} ${view.h}`);
  svg.setAttribute("preserveAspectRatio", "xMidYMid meet");
  svg.innerHTML = "";
  const box = svg.getBoundingClientRect();
  const upx = Math.max(view.w / Math.max(box.width, 1), view.h / Math.max(box.height, 1));
  const fs = upx * 14;
  const mk = (tag, attrs, parent) => { const e = document.createElementNS(SVGNS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); (parent || svg).appendChild(e); return e; };

  // defs: tom de calcario (este PC) e de lápis (outro PC)
  const defs = mk("defs", {});
  const grad = (id, a, b) => {
    const g = mk("linearGradient", { id, x1: "0", y1: "0", x2: "0", y2: "1" }, defs);
    mk("stop", { offset: "0", "stop-color": a }, g);
    mk("stop", { offset: "1", "stop-color": b }, g);
  };
  grad("gOwn", "#F8F0DC", "#E1D0A8");
  grad("gRem", "#82ABFF", "#4471DF");

  const drawSet = (list, kind, nameOf, extra) => {
    const g = mk("g", { class: "m " + kind + extra });
    list.forEach((m, i) => {
      const hw = Math.min(m[2], m[3]) * 0.022;
      mk("rect", { class: "bezel", x: m[0] - hw, y: m[1] - hw, width: m[2] + hw * 2, height: m[3] + hw * 2, rx: hw * 1.6 }, g);
      mk("rect", { class: "scr", x: m[0], y: m[1], width: m[2], height: m[3], rx: hw * 0.7, fill: `url(#g${kind === "own" ? "Own" : "Rem"})` }, g);
      mk("text", { class: "m-name", x: m[0] + m[2] / 2, y: m[1] + m[3] / 2 - fs * 0.62, "font-size": fs * 1.85 }, g).textContent = nameOf(i);
      mk("text", { class: "m-res", x: m[0] + m[2] / 2, y: m[1] + m[3] / 2 + fs * 1.05, "font-size": fs * 0.72 }, g).textContent = `${m[2]} × ${m[3]}`;
    });
    return g;
  };
  drawSet(own, "own", (i) => String(i + 1), "");
  const gRem = drawSet(rem, "rem", (i) => String.fromCharCode(65 + i), dragOff ? " drag" : "");

  // pontes: onde as bordas se encostam, o cursor passa (tracejada = travada)
  const segs = [];
  for (const a of own.map(R)) for (const b of rem.map(R)) {
    if (a.r === b.l || a.l === b.r) {
      const x = a.r === b.l ? a.r : a.l, t = Math.max(a.t, b.t), bt = Math.min(a.b, b.b);
      if (bt > t) segs.push([x, t, x, bt]);
    }
    if (a.b === b.t || a.t === b.b) {
      const y = a.b === b.t ? a.b : a.t, l = Math.max(a.l, b.l), r = Math.min(a.r, b.r);
      if (r > l) segs.push([l, y, r, y]);
    }
  }
  for (const [x1, y1, x2, y2] of segs) mk("line", { class: "bridge-glow" + (locked ? " locked" : ""), x1, y1, x2, y2 });
  for (const [x1, y1, x2, y2] of segs) mk("line", { class: "bridge" + (locked ? " locked" : ""), x1, y1, x2, y2 });

  // nomes dos grupos: do lado de fora (em cima, ou embaixo se o outro grupo estiver em cima)
  const bo = bbox(own), br = bbox(rem);
  const remAbove = br.b <= bo.t, remBelow = br.t >= bo.b;
  const gy = (b, below) => (below ? b.b + fs * 1.15 : b.t - fs * 0.75);
  mk("text", { class: "group", x: bo.l, y: gy(bo, remAbove), "font-size": fs * 0.78 }).textContent = "Este PC";
  mk("text", { class: "group", x: br.l, y: gy(br, remBelow), "font-size": fs * 0.78 }).textContent = fromNet ? "Outro PC" : "Outro PC (estimado)";

  if (cfg.mode === 0) gRem.addEventListener("pointerdown", startDrag);
}

function startDrag(e) {
  if (cfg.mode !== 0) return;
  const svg = $("canvas");
  const ctm = svg.getScreenCTM().inverse();
  const pt = (ev) => { const p = svg.createSVGPoint(); p.x = ev.clientX; p.y = ev.clientY; return p.matrixTransform(ctm); };
  const start = pt(e), base = layout();
  let cur = base;
  svg.setPointerCapture(e.pointerId);
  const move = (ev) => {
    const p = pt(ev);
    cur = [Math.round(base[0] + p.x - start.x), Math.round(base[1] + p.y - start.y)];
    drawMonitors(cur);
  };
  const up = () => {
    svg.removeEventListener("pointermove", move);
    svg.removeEventListener("pointerup", up);
    cfg.layout = snap(cur);
    cfg.side = sideOf(cfg.layout);
    saveLayout();
    view = null;
    render();
  };
  svg.addEventListener("pointermove", move);
  svg.addEventListener("pointerup", up);
}

// ---------- desenho geral
let drawTurn = 0;
async function render() {
  const m = cfg.mode;
  $("v-main").classList.toggle("running", running);
  $("v-main").classList.toggle("local", m === 3);
  $("c-status").classList.toggle("noduo", m === 3);
  $("duo").hidden = m === 3;
  $("duo").classList.toggle("flip", m === 0 && cfg.side === 0);
  $("duo-own").textContent = myName || "Este PC";
  $("duo-rem").textContent = lastName() || "Outro PC";
  $("mode-stop").hidden = !running;

  const ul = $("modes");
  ul.innerHTML = "";
  MODES.forEach(([name, about], i) => {
    const li = document.createElement("li");
    const b = document.createElement("button");
    b.type = "button";
    b.className = i === m ? "on" : "";
    b.disabled = running || (linux && i !== 0);
    b.innerHTML = `<span class="mode-ic">${MODE_ICONS[i]}</span><b></b><small></small>`;
    b.querySelector("b").textContent = name;
    b.querySelector("small").textContent = i === m ? about : ""; // so o modo escolhido explica o que faz
    b.title = linux && i !== 0 ? "Só no Windows por enquanto." : about;
    b.onclick = () => { cfg.mode = i; save(); render(); };
    li.appendChild(b);
    ul.appendChild(li);
  });

  const net = m !== 3;
  $("ip").disabled = running || !net || m === 1;
  $("port").disabled = running || !net;
  $("pass").disabled = running || !net;
  $("ip-label").textContent = m === 2 ? "IP do outro PC" : "IP do outro PC (vazio = esperar por ele)";
  $("net").disabled = running;
  // com o programa rodando, os campos de conexao saem da tela
  $("c-conn").hidden = running || !net;
  $("c-myip").hidden = !net || linked;
  $("manual").hidden = m === 1;

  $("c-mon").classList.toggle("off", m !== 0);
  $("mon-add").disabled = fromNet;
  $("mon-del").disabled = fromNet || remoteList().length < 2;
  drawMonitors();

  $("o-two").classList.toggle("off", m !== 0 || running || linux);
  $("two").checked = cfg.two;
  $("o-direct").hidden = m !== 0 || !cfg.two || linux; // so faz sentido com dois cursores
  $("direct").checked = cfg.direct;
  $("auto").checked = cfg.auto;
  $("recon").checked = cfg.reconnect;
  $("o-full").classList.toggle("off", m !== 0 || linux);
  $("lockfull").checked = cfg.lock_full;

  // os nomes vem antes: dois desenhos ao mesmo tempo misturariam as linhas
  const turn = ++drawTurn;
  const names = await Promise.all(cfg.hk.map((h) => invoke("key_name", h)));
  if (turn !== drawTurn) return;

  // os mesmos atalhos aparecem na tela principal, no cartao "Atalhos rápidos"
  $("tip-back").textContent = names[0];
  $("tip-switch").textContent = names[1];
  $("tip-lock").textContent = names[5];

  const hks = $("hks");
  hks.replaceChildren();
  const note = $("mon-note");
  note.classList.toggle("locked", locked);
  note.textContent = locked ? `Borda travada: o cursor não troca de PC. ${linux ? "Destrave pelo atalho no outro PC." : names[5] + " destrava."}`
    : "Arraste o bloco azul para onde o outro PC fica na sua mesa. O cursor passa pela linha dourada.";
  for (const i of HK_ORDER) {
    const row = document.createElement("div");
    row.className = "hk";
    const label = document.createElement("small");
    label.textContent = HK_ROWS[i];
    const b = document.createElement("button");
    b.type = "button";
    b.className = "keycap" + (capture === i ? " listen" : "");
    b.textContent = capture === i ? "Aperte a tecla..." : names[i];
    b.onclick = () => { capture = i; hint(""); render().then(() => hks.children[HK_ORDER.indexOf(i)].lastChild.focus()); };
    // so vale sair do botao que ainda esta na tela (redesenhar tambem tira o foco)
    b.onblur = () => { if (capture === i && b.isConnected && b.classList.contains("listen")) { capture = null; render(); } };
    b.onkeydown = (e) => onKey(e, i);
    row.append(label, b);
    hks.appendChild(row);
  }

  const go = $("go");
  go.classList.toggle("stop", running);
  go.textContent = running ? "Parar" : "Iniciar";
}

function hint(t) {
  const h = $("hk-hint");
  h.textContent = t || "Ctrl+Alt+End sempre devolve o controle ao PC de origem.";
  h.classList.toggle("hk-warn", !!t);
}

async function onKey(e, i) {
  if (capture !== i) return;
  e.preventDefault();
  if (e.code === "Escape") { capture = null; render(); return; }
  const vk = await invoke("key_code", { code: e.code, solo: i === 4 });
  if (vk == null) return;
  const mods = (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.altKey ? 4 : 0);
  const solo = vk >= 0xa0 && vk <= 0xa5;
  if (i !== 4 && mods === 0) { hint("Use Ctrl ou Alt junto, senão a tecla deixa de funcionar na digitação."); return; }
  cfg.hk[i] = { mods: i === 4 || solo ? 0 : mods, vk };
  capture = null;
  hint("");
  save();
  render();
}

// ---------- acoes
const lastName = () => (cfg.last && cfg.last !== "?" ? cfg.last : "");

// auto = o proprio Horus iniciou (abriu com "Conectar sozinho" ou com o Windows)
async function begin(auto) {
  follow = auto === true && cfg.reconnect;
  linked = locked = false;
  downAt = Date.now();
  try {
    await invoke("start", { cfg });
  } catch (e) {
    setStatus("err", "Não iniciou", String(e));
    return;
  }
  running = true;
  const other = `Conecta assim que ${lastName() || "o outro PC"} abrir o Horus.`;
  const wait = cfg.mode === 3 ? ["Escolha o mouse 2", "Aperte o botao do meio no mouse que sera o mouse 2."]
    : cfg.mode === 1 || ((cfg.mode === 0 || cfg.mode === 4) && !cfg.ip.trim()) ? ["Aguardando", follow ? other : "O outro PC ainda não conectou."]
    : ["Conectando", follow ? other : "Procurando o outro PC..."];
  setStatus("wait", ...wait);
  log("[ui] iniciado", "me");
  if (!cfg.pass && cfg.mode !== 3) log("[ui] sem senha: so PCs da rede local conseguem conectar.", "me");
  render();
}

async function end() {
  await invoke("stop");
  wokeAt = 0;
  follow = linked = locked = false;
  running = false;
  setStatus("idle", "Parado", START_HINT);
  log("[ui] parado", "me");
  render();
}

function onLine(line) {
  // linhas de dados do motor (nao aparecem no registro)
  if (line.startsWith("@remote_mons ")) {
    const list = line.slice(13).split(";").map((m) => m.split(",").map(Number)).filter((m) => m.length === 4 && m[2] > 0 && m[3] > 0);
    if (list.length) {
      cfg.remote = list;
      fromNet = true;
      save();
      view = null;
      render();
    }
    return;
  }
  if (line.startsWith("@layout ")) {
    const [x, y] = line.slice(8).split(",").map(Number);
    if (!isNaN(x) && !isNaN(y)) { cfg.layout = [x, y]; cfg.side = sideOf(cfg.layout); save(); view = null; render(); }
    return;
  }
  if (line.startsWith("@lock ")) { locked = line.endsWith("1"); render(); return; }
  if (line.startsWith("@macs ")) { cfg.macs = line.slice(6).trim(); save(); return; }
  if (line.startsWith("@peer ")) { cfg.last = line.slice(6).trim() || "?"; save(); render(); return; }
  log(line);
  const who = lastName() || "o outro PC";
  if (line.includes("pareado")) {
    linked = true;
    follow = cfg.reconnect;
    wokeAt = 0;
    cfg.macs = "";
    cfg.last = "?"; // o nome vem logo depois (as versoes antigas nao mandam)
    save();
    render();
  } else if (line.includes("[rede] desconectado")) { linked = false; downAt = Date.now(); render(); }
  // esperando sozinho o outro PC abrir: ele nao responder ainda e normal, nao e falha
  if (wokeAt && !linked && /recusou a conexao|Sem resposta de|inalcancavel|aguardando conexao/.test(line)) wakeStatus();
  else if (follow && !linked && /recusou a conexao|Sem resposta de|inalcancavel/.test(line)) setStatus("wait", "Procurando", `Conecta assim que ${who} abrir o Horus.`);
  else if (follow && !linked && line.includes("aguardando conexao")) setStatus("wait", "Aguardando", `Conecta assim que ${who} abrir o Horus.`);
  else if (line.startsWith("[erro] ")) setStatus("err", "Falha", line.slice(7));
  else if (line.includes("pareado")) setStatus("ok", "Conectado", "Pareado com o outro PC.");
  else if (line.startsWith("[aviso] Conectado, mas")) setStatus("wait", "Conectado com ressalva", "Conectado, mas" + line.slice(22));
  else if (line.includes("controlando o OUTRO PC")) setStatus("ctl", "No outro PC", "Para voltar: " + (line.split("Volte com: ")[1] || "Ctrl+Alt+End"));
  else if (line.includes("controle de volta") || line.includes("controle devolvido")) setStatus("ok", "Conectado", "O controle está neste PC.");
  else if (line.includes("desconectado")) { if (st.kind !== "err") setStatus("wait", "Conexão perdida", "Tentando de novo..."); }
  else if (line.includes("aguardando conexao")) setStatus("wait", "Aguardando", "O outro PC ainda não conectou.");
  else if (line.includes("Mouse 2 definido")) setStatus("ok", "Mouse 2 ativo", "O 2º cursor na tela é o segundo mouse.");
}

async function update() {
  const btn = $("upd"), txt = $("upd-text");
  if (upd === "busy") return;
  btn.disabled = true;
  if (upd === "ready") {
    upd = "busy";
    txt.textContent = "Baixando...";
    log("[ui] baixando a atualizacao e conferindo o SHA256...", "me");
    try {
      await invoke("install_update"); // fecha e reabre na versao nova
    } catch (e) {
      log("[erro] atualizacao: " + e);
      upd = "idle";
      btn.classList.remove("ready");
      txt.textContent = "Procurar";
    }
    btn.disabled = false;
    return;
  }
  upd = "busy";
  txt.textContent = "Procurando...";
  try {
    const tag = await invoke("check_update");
    if (tag) {
      upd = "ready";
      btn.classList.add("ready");
      txt.textContent = "Atualizar para " + tag;
      log(`[ui] nova versao ${tag} disponivel; clique de novo para instalar.`, "me");
    } else {
      upd = "idle";
      txt.textContent = "Procurar";
      log(`[ui] versao ${version} e a mais recente.`, "me");
    }
  } catch (e) {
    upd = "idle";
    txt.textContent = "Procurar";
    log("[erro] atualizacao: " + e);
  }
  btn.disabled = false;
}

// ---------- faixa de rede (varias redes no mesmo PC: usa so a escolhida pelo IP)
async function setRange(v) {
  cfg.net = v;
  // o IP do outro PC que ficou de outra rede so daria erro: a busca acha o novo
  const ip = cfg.ip.trim();
  if (ip && !(await invoke("ip_in_range", { ip, range: v }))) {
    cfg.ip = $("ip").value = "";
    log(`[ui] o IP ${ip} e de outra rede e foi apagado`, "me");
  }
  if (!running) setStatus("idle", "Parado", START_HINT);
  save();
  log("[ui] " + (v ? "usando so a faixa " + v : "usando todas as redes"), "me");
  render();
  // o lado Rust recebe a faixa nova pelo save()
  setTimeout(() => { refreshIp(); refreshPeers(); }, 150);
}
function ipRow(title, sub, range, vpn) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "ip-opt" + (range === cfg.net ? " on" : "");
  const main = document.createElement("span");
  main.className = "ip-opt-main";
  const t = document.createElement("b");
  t.textContent = title;
  const s = document.createElement("small");
  s.textContent = sub;
  if (vpn) { const v = document.createElement("em"); v.className = "badge-vpn"; v.textContent = "VPN"; s.appendChild(v); }
  main.append(t, s);
  const chk = document.createElementNS(SVGNS, "svg");
  chk.setAttribute("viewBox", "0 0 24 24");
  chk.setAttribute("class", "ip-check");
  chk.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(SVGNS, "path");
  p.setAttribute("d", "m5 12.5 4.5 4.5L19 7.5");
  chk.appendChild(p);
  b.append(main, chk);
  b.onclick = () => { $("ipdlg").close(); setRange(range); };
  return b;
}
async function openIps() {
  let list = [];
  $("ip-err").hidden = true;
  try { list = await invoke("interfaces"); } catch (e) { $("ip-err").textContent = String(e); $("ip-err").hidden = false; }
  $("ip-list").replaceChildren(
    ...list.map((i) => ipRow(i.ip, i.name, i.range, i.private === false)),
    ipRow("Todas as redes", "Não filtrar por faixa de IP", ""),
  );
  $("net-own").value = list.some((i) => i.range === cfg.net) ? "" : cfg.net;
  $("ipdlg").showModal();
}
function bindRange() {
  $("net").onclick = openIps;
  $("ip-close").onclick = () => $("ipdlg").close();
  const use = async () => {
    try {
      const v = await invoke("net_range", { text: $("net-own").value });
      $("ipdlg").close();
      setRange(v);
    } catch (e) { $("ip-err").textContent = String(e); $("ip-err").hidden = false; }
  };
  $("net-use").onclick = use;
  $("net-own").onkeydown = (e) => { if (e.key === "Enter") use(); };
}

// ---------- IP deste PC
async function refreshIp() {
  try {
    const r = await invoke("local_ip");
    myIp = r.main;
    $("t-ipv").textContent = myIp || (cfg.net ? "sem IP" : "sem rede");
    $("t-ip").title = (r.all.length > 1 ? "Todos: " + r.all.join(", ") + "\n" : "") + "Clique para copiar";
  } catch (e) {}
}

// ---------- PCs achados na rede
const PEER_ICON = {
  monitor: '<svg viewBox="0 0 24 24"><rect x="3" y="4.5" width="18" height="12.5" rx="2"/><path d="M8.5 20.5h7M12 17v3.5"/></svg>',
  power: '<svg viewBox="0 0 24 24"><path d="M12 3.5v8"/><path d="M7.2 6.6a7.5 7.5 0 1 0 9.6 0"/></svg>',
  radar: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="2.2"/><path d="M7.8 16.2a6 6 0 0 1 0-8.4M16.2 7.8a6 6 0 0 1 0 8.4M4.9 19.1a10 10 0 0 1 0-14.2M19.1 4.9a10 10 0 0 1 0 14.2"/></svg>',
};
function emptyPeers(title, sub) {
  const box = document.createElement("div");
  box.className = "peers-empty";
  box.innerHTML = `<span class="empty-ic">${PEER_ICON.radar}</span><div><b></b><small></small></div>`;
  box.querySelector("b").textContent = title;
  box.querySelector("small").textContent = sub;
  return box;
}

let peerList = [];
async function refreshPeers() {
  let r;
  try { r = await invoke("peers"); } catch (e) { return; }
  peerList = r.list;
  chase();
  wakeCheck();
  const box = $("peers");
  // conectado: a lista some (nao precisa mais) e o status volta a ter o espaco todo
  const show = cfg.mode !== 3 && st.kind !== "ok" && st.kind !== "ctl";
  $("c-peers").hidden = !show;
  const key = JSON.stringify([r, cfg.mode, cfg.net, cfg.ip, cfg.port, running, show, canWake()]);
  if (box.dataset.key === key) return;
  box.dataset.key = key;
  box.innerHTML = "";
  if (!show) return;
  if (!r.listening) {
    box.appendChild(emptyPeers("Busca indisponível", "A porta 47777 está ocupada por outro programa."));
    return;
  }
  if (canWake()) {
    const row = document.createElement("div");
    row.className = "peer";
    row.innerHTML = `<span class="peer-ic wake">${PEER_ICON.power}</span><div class="pi"><b></b><small>fora da rede</small></div><button class="btn btn-join" type="button" title="Liga o PC pela rede (Wake-on-LAN)">Ligar</button>`;
    row.querySelector("b").textContent = lastName();
    row.querySelector("button").onclick = wakePeer;
    box.appendChild(row);
    return;
  }
  if (!peerList.length) {
    const sub = r.outside ? `${r.outside} PC(s) fora da faixa ${cfg.net}. Troque em Selecionar IP.`
      : cfg.net ? `Procurando na faixa ${cfg.net}...` : "Abra o Horus no outro PC. Ele aparece aqui sozinho.";
    box.appendChild(emptyPeers("Procurando PCs...", sub));
    return;
  }
  for (const p of peerList.slice(0, 5)) {
    const row = document.createElement("div");
    row.className = "peer";
    row.innerHTML = `<span class="peer-ic">${PEER_ICON.monitor}</span><div class="pi"><b></b><small><span class="ip"></span><i></i></small></div><button class="btn btn-join" type="button"></button>`;
    row.querySelector("b").textContent = p.name;
    row.querySelector(".ip").textContent = p.ip + (p.port !== "7777" ? ":" + p.port : "");
    const badge = row.querySelector("i");
    badge.className = "peer-state " + p.state;
    badge.textContent = p.state;
    const b = row.querySelector("button");
    const cur = cfg.ip.trim() === p.ip && running;
    b.classList.toggle("cur", cur);
    b.textContent = cur ? "Em uso" : "Conectar";
    b.disabled = cur;
    b.title = "Usar o IP " + p.ip + " e iniciar";
    b.onclick = () => connectTo(p);
    box.appendChild(row);
  }
}

// ---------- ligar o outro PC pela rede (Wake-on-LAN)
let wokeAt = 0; // quando o pedido foi mandado (0 = nenhum esperando)
const canWake = () => !linked && !!lastName() && !!cfg.macs && !peerList.some((p) => p.name === cfg.last);
const wakeStatus = () => setStatus("wait", "Ligando", `Pedi para ${lastName()} ligar. Conecta quando o Horus abrir la.`);
async function wakePeer() {
  try { await invoke("wake", { macs: cfg.macs }); } catch (e) { setStatus("err", "Nao liguei", String(e)); return; }
  log("[ui] pedido para ligar " + lastName() + " mandado na rede", "me");
  wokeAt = Date.now();
  if (!running && !cfg.pass_lost) await begin(true);
  if (st.kind !== "err") wakeStatus();
}
function wakeCheck() {
  if (!wokeAt) return;
  if (peerList.some((p) => p.name === cfg.last)) { wokeAt = 0; return; }
  if (Date.now() - wokeAt < 180000) return;
  wokeAt = 0;
  log(`[aviso] ${lastName()} nao apareceu em 3 minutos. Confira nele: Wake-on-LAN na BIOS, permissao da placa de rede, cabo de rede, e se o Horus abre junto com o sistema.`);
  setStatus("wait", "Nao apareceu", `${lastName()} nao respondeu. Veja o registro.`);
}

// Conectar sozinho: acha o ultimo PC pelo nome, mesmo que o IP dele tenha mudado, e evita que os dois
// fiquem so conectando (ou so esperando): o nome que vem antes no alfabeto espera, o outro conecta.
let chasing = false;
async function chase() {
  if (chasing || !follow || !running || linked || !lastName() || Date.now() - downAt < 7000) return;
  const p = peerList.find((x) => x.name === cfg.last);
  if (!p || cfg.mode === 1 || cfg.mode === 3) return;
  const both = cfg.mode !== 2, a = myName.toLowerCase(), b = p.name.toLowerCase();
  const mine = cfg.ip.trim();
  let ip = mine, port = cfg.port;
  if (both && mine && p.state === "ativo" && a < b) ip = "";
  else if (mine ? p.state === "esperando" && (mine !== p.ip || port !== p.port) : p.state === "esperando" && a > b) { ip = p.ip; port = p.port; }
  if (ip === mine && port === cfg.port) return;
  chasing = true;
  cfg.ip = $("ip").value = ip;
  cfg.port = $("port").value = port;
  save();
  log("[ui] " + (ip ? `${p.name} achado em ${ip}: conectando` : `${p.name} ja esta conectando neste PC: esperando por ele`), "me");
  await end();
  await begin(true);
  chasing = false;
}

async function connectTo(p) {
  if (cfg.mode === 1 || cfg.mode === 3) cfg.mode = 0; // modos que conectam: vai e volta, enviar, 2 cursores
  cfg.ip = p.ip;
  cfg.port = p.port;
  $("ip").value = cfg.ip;
  $("port").value = cfg.port;
  save();
  log("[ui] conectando em " + p.name + " (" + p.ip + ")", "me");
  if (running) await end();
  await begin();
  refreshPeers();
}

// ---------- Linux: permissao do mouse e do teclado virtuais (/dev/uinput)
function setPerm(ok) {
  const b = $("t-admin"), t = $("t-adm");
  b.textContent = ok ? "Liberada" : "Liberar";
  b.classList.toggle("btn-gold", !ok);
  t.title = ok ? "Este PC pode receber o mouse e o teclado." : "Clique para liberar (pede a senha do Linux uma vez).";
  $("admin-warn").hidden = ok;
  b.disabled = ok;
  b.onclick = ok ? null : async () => {
    b.textContent = "...";
    try {
      await invoke("grant_input");
      setPerm(true);
      log("[ui] permissao do mouse e do teclado liberada", "me");
    } catch (e) {
      setPerm(false);
      setStatus("err", "Permissao", String(e));
    }
  };
}

// ---------- ligacoes
function bind() {
  bindRange();
  $("ip").oninput = (e) => { cfg.ip = e.target.value; save(); };
  $("port").oninput = (e) => { cfg.port = e.target.value.replace(/\D/g, "").slice(0, 5); e.target.value = cfg.port; save(); render(); };
  $("pass").oninput = (e) => { cfg.pass = e.target.value; cfg.pass_lost = false; save(); };
  $("showpass").onclick = () => { const p = $("pass"); p.type = p.type === "password" ? "text" : "password"; $("showpass").textContent = p.type === "password" ? "Ver" : "Ocultar"; };
  $("two").onchange = (e) => { cfg.two = e.target.checked; save(); render(); };
  $("direct").onchange = (e) => { cfg.direct = e.target.checked; save(); };
  $("recon").onchange = (e) => { cfg.reconnect = e.target.checked; follow = cfg.reconnect && linked; save(); };
  $("lockfull").onchange = (e) => { cfg.lock_full = e.target.checked; save(); };
  $("auto").onchange = async (e) => {
    const on = e.target.checked;
    try {
      const where = await invoke("autostart", { on });
      cfg.auto = on;
      save();
      if (on) log(`[ui] inicia com o ${linux ? "Linux" : "Windows"} a partir de ${where}`, "me");
    } catch (err) {
      e.target.checked = !on;
      setStatus("err", "Iniciar com o " + (linux ? "Linux" : "Windows") + " falhou", String(err));
    }
  };
  $("mon-add").onclick = () => {
    const list = remoteList().slice(), g = bbox(list);
    list.push([g.r, g.t, 1920, 1080]);
    cfg.remote = list;
    if (cfg.layout) cfg.layout = snap(cfg.layout);
    saveLayout(); view = null; render();
  };
  $("mon-del").onclick = () => {
    const list = remoteList().slice(0, -1);
    if (!list.length) return;
    cfg.remote = list;
    if (cfg.layout) cfg.layout = snap(cfg.layout);
    saveLayout(); view = null; render();
  };
  $("mon-auto").onclick = () => { cfg.layout = null; cfg.side = 1; cfg.layout = autoLayout(1); saveLayout(); view = null; render(); };
  $("hk-reset").onclick = () => { cfg.hk = defaults.map((h) => ({ ...h })); hint(""); save(); render(); };
  $("tips-more").onclick = () => showTab("keys");
  $("go").onclick = () => { if (running) end(); else { cfg.pass_lost = false; begin(); } };
  $("log-clear").onclick = () => ($("log").innerHTML = "");
  $("quit").onclick = () => invoke("quit");
  $("upd").onclick = update;
  $("t-ip").onclick = async () => {
    if (!myIp) return;
    try { await navigator.clipboard.writeText(myIp); } catch (e) { return; }
    const b = $("t-ipv");
    b.textContent = "copiado";
    setTimeout(() => (b.textContent = myIp), 1200);
  };
  document.addEventListener("contextmenu", (e) => e.preventDefault());
  window.addEventListener("resize", () => { if (!$("v-mon").hidden) drawMonitors(); });
}

// monitores deste PC podem mudar (ligar/desligar um monitor): confere de vez em quando
setInterval(async () => {
  const now = await invoke("monitors");
  if (JSON.stringify(now) !== JSON.stringify(own)) { own = now; view = null; render(); }
}, 3000);

(async () => {
  const init = await invoke("init");
  cfg = init.cfg;
  defaults = init.defaults;
  version = init.version;
  running = init.running;
  own = await invoke("monitors");
  linux = init.os === "linux";
  myName = init.name;
  if (linux) {
    $("tab-mouse").hidden = true; // a aparencia do cursor ainda e so do Windows
    cfg.mode = 0; // os outros modos ainda sao so do Windows
    $("t-adm").hidden = false;
    $("auto-l").textContent = "Iniciar com o Linux";
    $("admin-warn").textContent = "Sem permissao para o mouse e o teclado virtuais: abra Ajustes, clique em Liberar e digite a senha do Linux (uma vez so).";
    setPerm(init.elevated);
  }
  refreshIp();
  refreshPeers();
  setInterval(refreshPeers, 2000);
  setInterval(refreshIp, 15000); // trocou de rede (Wi-Fi, cabo): atualiza
  $("t-sub").textContent = "Versão " + version;
  if (!linux) $("admin-warn").hidden = init.elevated;
  $("ip").value = cfg.ip;
  $("port").value = cfg.port;
  $("pass").value = cfg.pass;
  $("manual").open = cfg.mode === 2 || !!cfg.ip.trim();
  bind();
  await listen("engine-line", (e) => onLine(e.payload));
  await listen("engine-died", () => {
    running = follow = linked = locked = false;
    setStatus("err", "O motor parou", "O programa de fundo fechou sozinho. Veja o registro.");
    render();
  });
  setStatus(st.kind, st.title, st.detail);
  await render();
  // a senha gravada nao abriu: nunca inicia sozinho sem senha no lugar dela
  if (cfg.pass_lost) setStatus("err", "Digite a senha", "A senha gravada não abre nesta conta do Windows. Digite de novo aqui embaixo.");
  else if (!running && (init.autostarted || (cfg.reconnect && cfg.last && cfg.mode !== 3))) begin(true);
})();
