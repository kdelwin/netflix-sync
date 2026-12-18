// Servidor de salas (WebSocket) para:
//  - Netflix Sync: retransmite play/pausa/seek
//  - Voz: señalización WebRTC (las llamadas van directo entre los participantes) + chat de texto
// También sirve la página web de Voz desde /public
const http = require('http');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');
const fortnite = require('./fortnite');

const PORT = process.env.PORT || 8080;
const PUBLIC = path.join(__dirname, 'public');
const rooms = new Map(); // clave de sala -> Set<ws>
const bots = new Map();  // clave de sala -> { id, name } de quien tiene al compa IA en la llamada

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
};

const server = http.createServer((req, res) => {
  const url = decodeURIComponent((req.url || '/').split('?')[0]);
  if (url === '/health') { res.writeHead(200, { 'Content-Type': 'text/plain' }); res.end('Netflix Sync OK'); return; }
  if (url.startsWith('/api/fortnite/')) { fortnite.handle(req, res, url); return; }

  const file = url === '/' ? 'index.html' : url.replace(/^\/+/, '');
  const full = path.normalize(path.join(PUBLIC, file));
  if (!full.startsWith(PUBLIC + path.sep)) { res.writeHead(403); res.end(); return; }

  fs.readFile(full, (err, data) => {
    if (err) { res.writeHead(404, { 'Content-Type': 'text/plain' }); res.end('No encontrado'); return; }
    res.writeHead(200, {
      'Content-Type': TYPES[path.extname(full)] || 'application/octet-stream',
      'Cache-Control': file === 'sw.js' || file === 'index.html' ? 'no-cache' : 'public, max-age=3600',
    });
    res.end(data);
  });
});

const wss = new WebSocketServer({ server });

function send(ws, msg) {
  if (ws.readyState === 1) ws.send(JSON.stringify(msg));
}

function broadcast(sender, msg, includeSelf = false) {
  const room = rooms.get(sender.room);
  if (!room) return;
  for (const ws of room) if (includeSelf || ws !== sender) send(ws, msg);
}

function leave(ws) {
  if (!ws.room) return;
  const room = rooms.get(ws.room);
  if (room) {
    room.delete(ws);
    if (bots.get(ws.room)?.id === ws.id) {
      bots.delete(ws.room);
      broadcast(ws, { type: 'bot', state: 'off', by: ws.id, name: ws.name });
    }
    if (room.size === 0) { rooms.delete(ws.room); bots.delete(ws.room); }
    else broadcast(ws, { type: 'presence', event: 'leave', id: ws.id, name: ws.name, count: room.size });
  }
  ws.room = null;
}

wss.on('connection', (ws) => {
  ws.id = crypto.randomUUID().slice(0, 8);
  ws.isAlive = true;
  ws.on('pong', () => (ws.isAlive = true));

  ws.on('message', (raw) => {
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }

    if (msg.type === 'join' && typeof msg.room === 'string') {
      leave(ws);
      const code = msg.room.trim().toUpperCase().slice(0, 32);
      if (!code) return;
      // Las salas de Voz van aparte de las de Netflix Sync
      ws.room = msg.app === 'voz' ? `voz:${code}` : code;
      ws.name = String(msg.name || 'Invitado').slice(0, 24);
      if (!rooms.has(ws.room)) rooms.set(ws.room, new Set());
      const room = rooms.get(ws.room);
      if (msg.app === 'voz') {
        send(ws, { type: 'peers', you: ws.id, peers: [...room].map((p) => ({ id: p.id, name: p.name })), bot: bots.get(ws.room) || null });
      }
      room.add(ws);
      broadcast(ws, { type: 'presence', event: 'join', id: ws.id, name: ws.name, count: room.size }, true);
      return;
    }

    if (!ws.room) return;

    // --- Netflix Sync ---
    if (['play', 'pause', 'seek', 'state', 'request_state'].includes(msg.type)) {
      broadcast(ws, {
        type: msg.type,
        time: Number(msg.time) || 0,
        paused: !!msg.paused,
        url: typeof msg.url === 'string' ? msg.url.slice(0, 200) : '',
        from: ws.name,
      });
      return;
    }

    // --- Voz: señalización WebRTC dirigida a un participante ---
    if (msg.type === 'signal' && typeof msg.to === 'string' && msg.data) {
      const room = rooms.get(ws.room);
      if (!room) return;
      for (const p of room) {
        if (p.id === msg.to) { send(p, { type: 'signal', from: ws.id, name: ws.name, data: msg.data }); break; }
      }
      return;
    }

    // --- Voz: chat de texto y estado (silenciado) ---
    if (msg.type === 'chat' && typeof msg.text === 'string' && msg.text.trim()) {
      broadcast(ws, { type: 'chat', id: ws.id, name: ws.name, text: msg.text.slice(0, 1000), at: Date.now() }, true);
      return;
    }
    // --- Voz: compa IA (solo una persona por sala lo puede tener conectado) ---
    if (msg.type === 'bot') {
      const cur = bots.get(ws.room);
      if (msg.state === 'on') {
        if (cur && cur.id !== ws.id) { send(ws, { type: 'bot', state: 'busy', by: cur.id, name: cur.name }); return; }
        bots.set(ws.room, { id: ws.id, name: ws.name });
        broadcast(ws, { type: 'bot', state: 'on', by: ws.id, name: ws.name }, true);
      } else if (cur?.id === ws.id) {
        if (msg.state === 'off') {
          bots.delete(ws.room);
          broadcast(ws, { type: 'bot', state: 'off', by: ws.id, name: ws.name }, true);
        } else if (msg.state === 'speaking' || msg.state === 'quiet') {
          broadcast(ws, { type: 'bot', state: msg.state, by: ws.id });
        } else if (msg.state === 'text' && typeof msg.text === 'string') {
          broadcast(ws, { type: 'bot', state: 'text', by: ws.id, text: msg.text.slice(0, 1000), at: Date.now() }, true);
        }
      }
      return;
    }
    if (msg.type === 'status') {
      broadcast(ws, { type: 'status', id: ws.id, muted: !!msg.muted });
    }
  });

  ws.on('close', () => leave(ws));
});

// Limpia conexiones muertas
setInterval(() => {
  for (const ws of wss.clients) {
    if (!ws.isAlive) { ws.terminate(); continue; }
    ws.isAlive = false;
    ws.ping();
  }
}, 30000);

server.listen(PORT, () => console.log(`Servidor escuchando en puerto ${PORT}`));
