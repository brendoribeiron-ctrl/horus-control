// Aba Cursores do Horus-control - feito por Brendo/Pocoyo. Aparencia dos cursores (src/cursor.rs).
const CUR = [
  { key: "red", own: false, title: "Mouse do outro PC", kinds: [["color", "Cor"], ["scheme", "Pacote"], ["image", "Imagem"]],
    note: "O cursor do outro PC quando ele aparece nesta tela.",
    packNote: "O cursor do outro PC usa a seta normal do pacote." },
  { key: "own", own: true, title: "Mouse deste PC", kinds: [["win", "Do Windows"], ["color", "Cor"], ["scheme", "Pacote"], ["image", "Imagem"]],
    note: "Só enquanto o Horus está aberto. Ao sair, volta o cursor do Windows.",
    packNote: "Troca todas as formas, com animação. Ao sair do Horus, volta o cursor do Windows." },
];
const SWATCHES = ["#eb323c", "#ff8a1f", "#ffd21f", "#35c759", "#1fc8d2", "#4f8cff", "#a259ff", "#ff5fb0"];
const IMG_MAX = 128;
let curs = null;       // { looks, defaults, images, pics }
let pickFor = null;    // qual cursor recebe o arquivo escolhido
let curErr = ["", ""];
let curTimer = null, curBusy = false, curAgain = false;

const toHex = (c) => "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
const fromHex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));

// secoes do menu: so uma aparece por vez
const SECTIONS = ["main", "mon", "mouse", "keys", "opts"];
function showTab(name) {
  for (const k of SECTIONS) {
    $("v-" + k).hidden = k !== name;
    const tab = $("tab-" + k);
    tab.classList.toggle("on", k === name);
    if (k === name) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  if (name === "mouse") loadCursors();
  if (name === "mon") { view = null; drawMonitors(); }
}

async function loadCursors() {
  try { curs = await invoke("cursor_get"); } catch (e) { log("[erro] cursores: " + e); return; }
  buildCards();
}

// grava e aplica; o controle deslizante manda varias mudancas seguidas, entao espera um pouco
function applyCursors() {
  clearTimeout(curTimer);
  curTimer = setTimeout(async () => {
    if (curBusy) { curAgain = true; return; }
    curBusy = true;
    try {
      const r = await invoke("cursor_set", { looks: curs.looks });
      curs.images = r.images;
      curs.sheets = r.sheets;
      curs.pics = r.pics; // looks fica o da tela: pode ter mudado enquanto gravava
      CUR.forEach((_, i) => drawPic(i));
    } catch (e) { log("[erro] cursores: " + e); }
    curBusy = false;
    if (curAgain) { curAgain = false; applyCursors(); }
  }, 120);
}

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

function buildCards() { CUR.forEach((_, i) => buildCard(i)); }

function buildCard(i) {
  const c = CUR[i], look = curs.looks[c.key], box = $("cur-" + c.key);
  box.innerHTML = "";

  const head = el("header", "cur-head");
  const title = el("div", "cur-title");
  title.append(el("span", "cur-dot " + c.key), el("h2", "", c.title));
  const reset = el("button", "btn btn-sm", "Padrão");
  reset.type = "button";
  reset.title = "Voltar ao cursor padrão";
  reset.onclick = () => { curs.looks[c.key] = structuredClone(curs.defaults[c.key]); curErr[i] = ""; buildCard(i); applyCursors(); };
  head.append(title, reset);

  const stage = el("div", "stage");
  stage.append(el("span", "stage-tag dark", "Escuro"), el("span", "stage-tag light", "Claro"), el("canvas"));
  const isImg = look.kind === "image";
  if (isImg) {
    stage.classList.add("pick");
    stage.title = "Clique no desenho para escolher a ponta do clique";
    stage.onclick = (e) => pickHot(i, e);
  }

  const seg = el("div", "seg");
  for (const [k, name] of c.kinds) {
    const b = el("button", look.kind === k ? "on" : "", name);
    b.type = "button";
    b.onclick = () => {
      if (k === "image" && !curs.images[i]) { chooseImage(i); return; }
      if (k === "scheme" && !curs.schemes.some((s) => s.id === look.scheme)) {
        if (!curs.schemes.length) { addPack(i); return; }
        look.scheme = curs.schemes[0].id;
      }
      look.kind = k; curErr[i] = ""; buildCard(i); applyCursors();
    };
    seg.append(b);
  }

  const opts = el("div", "cur-opts");
  if (look.kind === "color") {
    const row = el("div", "swatches");
    const cur = toHex(look.color);
    const mark = () => row.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.c === toHex(look.color)));
    for (const s of SWATCHES) {
      const b = el("button");
      b.type = "button";
      b.style.background = s;
      b.dataset.c = s;
      b.title = s;
      b.onclick = () => { look.color = fromHex(s); any.value = s; mark(); applyCursors(); };
      row.append(b);
    }
    const any = el("input");
    any.type = "color";
    any.value = cur;
    any.title = "Outra cor";
    any.oninput = () => { look.color = fromHex(any.value); mark(); applyCursors(); };
    row.append(any);
    mark();
    opts.append(row);
  } else if (look.kind === "scheme") {
    const s = el("select");
    s.append(...curs.schemes.map((x) => new Option(x.name, x.id)));
    if (!curs.schemes.some((x) => x.id === look.scheme)) s.prepend(new Option("Pacote nao encontrado", look.scheme));
    s.value = look.scheme;
    s.onchange = () => { look.scheme = s.value; curErr[i] = ""; buildCard(i); applyCursors(); };
    const add = el("button", "btn btn-sm", "Adicionar");
    add.type = "button";
    add.title = "Escolha o arquivo .inf do pacote ou qualquer cursor da pasta dele";
    add.onclick = () => addPack(i);
    opts.append(s, add);
    if (curs.schemes.some((x) => x.id === look.scheme && x.mine)) {
      const del = el("button", "btn btn-sm btn-danger", "Remover");
      del.type = "button";
      del.onclick = async () => {
        try { curs = await invoke("cursor_pack_remove", { id: look.scheme }); curErr[i] = ""; } catch (e) { curErr[i] = String(e); }
        buildCards();
      };
      opts.append(del);
    }
  } else if (isImg) {
    const b = el("button", "btn btn-gold btn-sm", "Trocar imagem");
    b.type = "button";
    b.onclick = () => chooseImage(i);
    opts.append(b, el("small", "opt-note", "A cruz marca a ponta do clique. Clique no desenho para mudar."));
  } else {
    opts.append(el("small", "opt-note", "O cursor do esquema escolhido no Windows."));
  }

  const size = el("label", "size");
  const val = el("b", "", look.size + "%");
  const range = el("input");
  range.type = "range"; range.min = 50; range.max = 400; range.step = 10; range.value = look.size;
  const fill = () => range.style.setProperty("--fill", ((range.value - range.min) / (range.max - range.min) * 100) + "%");
  fill();
  range.oninput = () => { look.size = Number(range.value); val.textContent = look.size + "%"; fill(); applyCursors(); };
  size.append(el("small", "", "Tamanho"), range, val);

  const note = el("p", "note" + (curErr[i] ? " hk-warn" : ""), curErr[i] || (look.kind === "scheme" ? c.packNote : look.kind === "image" && c.own ? "A imagem troca só a seta. " + c.note : c.note));
  box.append(head, stage, seg, opts, size, note);
  drawPic(i);
}

// desenho em tamanho real (cada pixel do cursor = um pixel da tela), em fundo escuro e claro
let picBox = [null, null];
function drawPic(i) {
  const cv = $("cur-" + CUR[i].key).querySelector("canvas"), p = curs.pics[i];
  if (!cv) return;
  const dpr = window.devicePixelRatio || 1, r = cv.parentElement.getBoundingClientRect();
  cv.width = Math.round(r.width * dpr); cv.height = Math.round(r.height * dpr);
  picBox[i] = null;
  if (!p) return;
  const g = cv.getContext("2d");
  const sheet = curs.sheets[i];
  if (CUR[i].own && sheet.length > 1) { drawSheet(g, cv, sheet); return; }
  const tmp = frameNow(p);
  const half = cv.width / 2, k = Math.min(1, (half - 8) / p.w, (cv.height - 8) / p.h);
  const w = p.w * k, h = p.h * k, y = Math.round((cv.height - h) / 2);
  const xs = [Math.round((half - w) / 2), Math.round(half + (half - w) / 2)];
  for (const x of xs) {
    g.drawImage(tmp, x, y, w, h);
    if (curs.looks[CUR[i].key].kind === "image") {
      const hx = x + (p.hot[0] + 0.5) * k, hy = y + (p.hot[1] + 0.5) * k;
      for (const [c, lw] of [["#000", 3 * dpr], ["#fff", dpr]]) {
        g.strokeStyle = c; g.lineWidth = lw;
        g.beginPath();
        g.moveTo(hx - 6 * dpr, hy); g.lineTo(hx + 6 * dpr, hy);
        g.moveTo(hx, hy - 6 * dpr); g.lineTo(hx, hy + 6 * dpr);
        g.stroke();
      }
    }
  }
  picBox[i] = { xs, y, w, h, dpr };
}

// quadro que deve aparecer agora (os desenhos chegam em base64 e viram canvas na primeira vez)
function frameNow(p) {
  if (!p.cv) {
    p.cv = p.frames.map((b) => {
      const c = el("canvas");
      c.width = p.w; c.height = p.h;
      c.getContext("2d").putImageData(new ImageData(Uint8ClampedArray.from(atob(b), (x) => x.charCodeAt(0)), p.w, p.h), 0, 0);
      return c;
    });
    p.total = p.ms.reduce((a, b) => a + b, 0);
  }
  return p.cv[frameIndex(p)];
}
function frameIndex(p) {
  if (p.ms.length < 2 || !p.total) return 0;
  let t = performance.now() % p.total, k = 0;
  while (k < p.ms.length - 1 && t >= p.ms[k]) t -= p.ms[k++];
  return k;
}

// anima os desenhos enquanto a aba esta aberta; so redesenha quando algum quadro muda
const drawn = ["", ""];
function animate() {
  if (curs && !$("v-mouse").hidden) CUR.forEach((c, i) => {
    const list = [curs.pics[i], ...(c.own ? curs.sheets[i].map((x) => x[1]) : [])].filter((p) => p && p.total);
    if (!list.some((p) => p.ms.length > 1)) return;
    const key = list.map(frameIndex).join();
    if (key !== drawn[i]) { drawn[i] = key; drawPic(i); }
  });
  requestAnimationFrame(animate);
}
requestAnimationFrame(animate);

// pacote: todas as formas, metade em fundo escuro e metade em claro
function drawSheet(g, cv, sheet) {
  const half = cv.width / 2, cols = 3, rows = Math.ceil(sheet.length / cols), cw = half / cols, ch = cv.height / rows;
  sheet.forEach(([, p], n) => {
    const c = frameNow(p), k = Math.min(1, (cw - 6) / p.w, (ch - 6) / p.h);
    const x = (n % cols) * cw + (cw - p.w * k) / 2, y = Math.floor(n / cols) * ch + (ch - p.h * k) / 2;
    for (const o of [0, half]) g.drawImage(c, Math.round(x + o), Math.round(y), p.w * k, p.h * k);
  });
}

async function addPack(i) {
  try {
    const r = await invoke("cursor_pack_add", { own: CUR[i].own });
    if (!r) return;
    curs = r;
    curErr[i] = "";
  } catch (e) { curErr[i] = String(e); }
  buildCards();
}

function pickHot(i, e) {
  const b = picBox[i];
  if (!b) return;
  const r = e.currentTarget.getBoundingClientRect();
  const x = (e.clientX - r.left) * b.dpr, y = (e.clientY - r.top) * b.dpr;
  const x0 = x < (r.width * b.dpr) / 2 ? b.xs[0] : b.xs[1];
  const pct = (v) => Math.round(Math.min(1, Math.max(0, v)) * 100);
  curs.looks[CUR[i].key].hot = [pct((x - x0) / b.w), pct((y - b.y) / b.h)];
  applyCursors();
}

// ---------- imagem escolhida pelo usuario
function chooseImage(i) { pickFor = i; $("cur-file").value = ""; $("cur-file").click(); }

const FRAMES_MAX = 60;

// .ani e um RIFF com varios .cur dentro: devolve os passos na ordem, com o tempo de cada um
function readAni(buf) {
  const u = new Uint8Array(buf), v = new DataView(buf);
  const tag = (o) => String.fromCharCode(...u.subarray(o, o + 4));
  if (u.length < 12 || tag(0) !== "RIFF" || tag(8) !== "ACON") return null;
  const icons = [];
  let rate = 6, rates = [], seq = [];
  const nums = (o, n) => Array.from({ length: Math.floor(n / 4) }, (_, k) => v.getUint32(o + k * 4, true));
  const walk = (o, end) => {
    while (o + 8 <= end) {
      const id = tag(o), n = Math.min(v.getUint32(o + 4, true), end - o - 8), b = o + 8;
      if (id === "icon") icons.push(buf.slice(b, b + n));
      else if (id === "LIST") walk(b + 4, b + n);
      else if (id === "anih" && n >= 32) rate = v.getUint32(b + 28, true) || 6;
      else if (id === "rate") rates = nums(b, n);
      else if (id === "seq ") seq = nums(b, n);
      o = b + n + (n & 1);
    }
  };
  walk(12, u.length);
  if (!icons.length) return null;
  return (seq.length ? seq : icons.map((_, k) => k)).filter((k) => icons[k]).map((k, i) => ({ buf: icons[k], ms: ((rates[i] || rate) * 1000) / 60 }));
}

// quadros da imagem: [{ img, ms }]. GIF, WEBP e PNG podem ser animados
async function readFrames(buf) {
  const ani = readAni(buf);
  if (ani) return Promise.all(ani.map(async (f) => ({ img: await createImageBitmap(new Blob([f.buf])), ms: f.ms })));
  const u = new Uint8Array(buf);
  const type = u[0] === 0x47 && u[1] === 0x49 ? "image/gif" : u[0] === 0x89 && u[1] === 0x50 ? "image/png" : u[0] === 0x52 && u[8] === 0x57 ? "image/webp" : "";
  if (type && window.ImageDecoder) {
    try {
      const dec = new ImageDecoder({ data: buf.slice(0), type });
      await dec.completed;
      await dec.tracks.ready;
      const out = [], n = dec.tracks.selectedTrack.frameCount;
      for (let k = 0; n > 1 && k < Math.min(n, 600); k++) {
        const { image } = await dec.decode({ frameIndex: k });
        const ms = (image.duration || 100000) / 1000;
        // muito quadro: junta os vizinhos, mantendo o tempo total
        if (k % Math.ceil(Math.min(n, 600) / FRAMES_MAX) === 0) out.push({ img: await createImageBitmap(image), ms: ms <= 10 ? 100 : ms });
        else out[out.length - 1].ms += ms <= 10 ? 100 : ms;
        image.close();
      }
      dec.close();
      if (out.length > 1) return out;
    } catch (e) { /* abre como imagem parada */ }
  }
  return [{ img: await createImageBitmap(new Blob([buf])), ms: 0 }];
}

function toB64(u8) {
  let s = "";
  for (let i = 0; i < u8.length; i += 32768) s += String.fromCharCode(...u8.subarray(i, i + 32768));
  return btoa(s);
}

// .cur traz a ponta do clique; a do maior desenho, que e o que o navegador abre
function curHot(buf) {
  const v = new DataView(buf);
  if (buf.byteLength < 22 || v.getUint16(0, true) !== 0 || v.getUint16(2, true) !== 2) return [0, 0];
  let best = null;
  for (let k = 0; k < v.getUint16(4, true) && 6 + k * 16 + 16 <= buf.byteLength; k++) {
    const o = 6 + k * 16, w = v.getUint8(o) || 256, h = v.getUint8(o + 1) || 256;
    if (!best || w * h > best.a) best = { a: w * h, hot: [v.getUint16(o + 4, true) / w, v.getUint16(o + 6, true) / h] };
  }
  return best ? best.hot.map((x) => Math.round(Math.min(1, x) * 100)) : [0, 0];
}

async function useImage(i, file) {
  const buf = await file.arrayBuffer();
  let list;
  try { list = await readFrames(buf); }
  catch (e) { throw "Nao consegui abrir esse arquivo. Use PNG, JPG, GIF, WEBP, BMP, ICO, CUR ou ANI."; }
  const step = Math.ceil(list.length / FRAMES_MAX);
  list = list.filter((f, k) => k % step === 0).map((f) => ({ img: f.img, ms: f.ms * step }));
  const W = list[0].img.width, H = list[0].img.height, k = Math.min(1, IMG_MAX / Math.max(W, H));
  const w = Math.max(1, Math.round(W * k)), h = Math.max(1, Math.round(H * k)), one = w * h * 4;
  const cv = el("canvas");
  cv.width = w; cv.height = h;
  const g = cv.getContext("2d", { willReadFrequently: true });
  g.imageSmoothingQuality = "high";
  const rgba = new Uint8Array(one * list.length);
  list.forEach((f, n) => {
    g.clearRect(0, 0, w, h);
    g.drawImage(f.img, 0, 0, w, h);
    rgba.set(g.getImageData(0, 0, w, h).data, one * n);
  });
  const ani = readAni(buf);
  curs = await invoke("cursor_image", { own: CUR[i].own, w, h, ms: list.map((f) => Math.round(f.ms)), rgba: toB64(rgba), hot: curHot(ani ? ani[0].buf : buf) });
}

$("cur-file").onchange = async (e) => {
  const f = e.target.files[0], i = pickFor;
  if (!f || i == null) return;
  try { await useImage(i, f); curErr[i] = ""; }
  catch (err) { curErr[i] = String(err); }
  buildCards();
};
for (const k of SECTIONS) $("tab-" + k).onclick = () => showTab(k);
$("state").onclick = () => showTab("main");
showTab("main");
window.addEventListener("resize", () => { if (curs && !$("v-mouse").hidden) CUR.forEach((_, i) => drawPic(i)); });
