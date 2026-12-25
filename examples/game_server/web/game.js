const $ = (id) => document.getElementById(id);
const map = $("map");
const pen = map.getContext("2d");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const tick = 50;
const reach = 100;
const keys = new Set();
const moves = { ArrowLeft: [-1, 0], KeyA: [-1, 0], ArrowRight: [1, 0], KeyD: [1, 0], ArrowUp: [0, -1], KeyW: [0, -1], ArrowDown: [0, 1], KeyS: [0, 1] };

let socket, me, size, before, now, pointer, sent;

const hue = (id) => (id * 137) % 360;

function connect() {
  me = size = before = now = pointer = sent = undefined;
  $("gone").hidden = true;
  $("crowd").textContent = "Đang kết nối…";
  socket = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/play`);
  socket.binaryType = "arraybuffer";
  socket.onmessage = (e) => read(new DataView(e.data));
  socket.onclose = (e) => {
    $("why").textContent = e.reason ? `Đã ngắt kết nối: ${e.reason}.` : e.code === 1001 ? "Máy chủ đang dừng." : "Mất kết nối tới máy chủ.";
    $("crowd").textContent = "Ngoại tuyến";
    $("gone").hidden = false;
    $("again").focus();
  };
}

function read(d) {
  if (d.getUint8(0) === 1) {
    me = d.getUint32(1);
    size = d.getUint16(5);
    return;
  }
  let at = 5;
  const u8 = () => d.getUint8(at++);
  const u16 = () => ((at += 2), d.getUint16(at - 2));
  const u32 = () => ((at += 4), d.getUint32(at - 4));
  const gems = Array.from({ length: u8() }, () => ({ x: u16(), y: u16() }));
  const players = new Map(Array.from({ length: u8() }, () => [u32(), { x: u16(), y: u16(), score: u16() }]));
  before = now;
  now = { gems, players, at: performance.now() };
  board(players);
  steer();
}

function board(players) {
  $("score").textContent = players.get(me)?.score ?? 0;
  $("crowd").textContent = `${players.size} người trong phòng`;
  const top = [...players].sort((a, b) => b[1].score - a[1].score || a[0] - b[0]).slice(0, 5);
  $("top").replaceChildren(...top.map(([id, p]) => {
    const row = document.createElement("li");
    const dot = document.createElement("i");
    const name = document.createElement("span");
    dot.style.background = `hsl(${hue(id)} 85% 66%)`;
    name.textContent = id === me ? "Bạn" : `Thợ ${id}`;
    row.classList.toggle("me", id === me);
    row.append(dot, name, String(p.score));
    return row;
  }));
}

function steer() {
  let x = 0, y = 0;
  for (const k of keys) { x += moves[k][0]; y += moves[k][1]; }
  if (pointer && !x && !y) {
    x = pointer.x - innerWidth / 2;
    y = pointer.y - innerHeight / 2;
    if (Math.hypot(x, y) < 24) x = y = 0;
  }
  const far = Math.hypot(x, y) || 1;
  const want = [Math.round((x / far) * reach), Math.round((y / far) * reach)];
  if (socket.readyState !== WebSocket.OPEN || String(want) === sent) return;
  sent = String(want);
  if (x || y) $("hint").classList.add("done");
  socket.send(new Int8Array(want));
}

function place(id, p, k) {
  const old = before?.players.get(id);
  return old ? { x: old.x + (p.x - old.x) * k, y: old.y + (p.y - old.y) * k } : p;
}

function draw(t) {
  requestAnimationFrame(draw);
  const dpr = devicePixelRatio || 1;
  const w = innerWidth, h = innerHeight;
  if (map.width !== Math.round(w * dpr) || map.height !== Math.round(h * dpr)) {
    map.width = Math.round(w * dpr);
    map.height = Math.round(h * dpr);
  }
  pen.setTransform(dpr, 0, 0, dpr, 0, 0);
  pen.fillStyle = "#150c2c";
  pen.fillRect(0, 0, w, h);
  if (!now || !size || !now.players.has(me)) return;
  const k = Math.min(1, (t - now.at) / tick);
  const eye = place(me, now.players.get(me), k);
  pen.translate(w / 2 - eye.x, h / 2 - eye.y);
  ground();
  for (const g of now.gems) gem(g, calm.matches ? 0 : Math.sin(t / 400 + g.x) * 4);
  for (const [id, p] of now.players) if (id !== me) orb(place(id, p, k), id);
  orb(eye, me);
}

function ground() {
  const floor = pen.createRadialGradient(size * .3, size * .3, 0, size / 2, size / 2, size * .8);
  floor.addColorStop(0, "#3c2a78");
  floor.addColorStop(.5, "#1d3f63");
  floor.addColorStop(1, "#0f4a4a");
  pen.fillStyle = floor;
  pen.beginPath();
  pen.roundRect(-30, -30, size + 60, size + 60, 60);
  pen.fill();
  pen.strokeStyle = "rgba(255,255,255,.45)";
  pen.lineWidth = 3;
  pen.stroke();
  pen.fillStyle = "rgba(255,255,255,.13)";
  for (let x = 100; x < size; x += 100) for (let y = 100; y < size; y += 100) pen.fillRect(x - 2, y - 2, 4, 4);
}

function gem({ x, y }, lift) {
  const glow = pen.createRadialGradient(x, y, 2, x, y, 46);
  glow.addColorStop(0, "rgba(255,212,121,.6)");
  glow.addColorStop(1, "rgba(255,212,121,0)");
  pen.fillStyle = glow;
  pen.fillRect(x - 46, y - 46, 92, 92);
  for (const [half, color] of [[13, "#ffd479"], [5, "#fff6df"]]) {
    pen.fillStyle = color;
    pen.beginPath();
    pen.moveTo(x, y - 18 + lift);
    pen.lineTo(x + half, y - 2 + lift);
    pen.lineTo(x, y + 20 + lift);
    pen.lineTo(x - half, y - 2 + lift);
    pen.fill();
  }
}

function orb({ x, y }, id) {
  const r = 26;
  const body = pen.createRadialGradient(x - 9, y - 12, 2, x, y, r);
  body.addColorStop(0, `hsl(${hue(id)} 100% 90%)`);
  body.addColorStop(.45, `hsl(${hue(id)} 85% 66%)`);
  body.addColorStop(1, `hsl(${hue(id)} 75% 42%)`);
  pen.fillStyle = body;
  pen.beginPath();
  pen.arc(x, y, r, 0, Math.PI * 2);
  pen.fill();
  pen.strokeStyle = id === me ? "#ffffff" : "rgba(255,255,255,.4)";
  pen.lineWidth = id === me ? 4 : 1.5;
  pen.stroke();
}

map.addEventListener("pointerdown", (e) => { pointer = { x: e.clientX, y: e.clientY }; map.setPointerCapture(e.pointerId); });
map.addEventListener("pointermove", (e) => { if (pointer) pointer = { x: e.clientX, y: e.clientY }; });
for (const end of ["pointerup", "pointercancel"]) map.addEventListener(end, () => (pointer = undefined));
addEventListener("keydown", (e) => { if (moves[e.code]) { keys.add(e.code); e.preventDefault(); } });
addEventListener("keyup", (e) => keys.delete(e.code));
addEventListener("blur", () => keys.clear());
$("again").addEventListener("click", connect);
connect();
requestAnimationFrame(draw);
