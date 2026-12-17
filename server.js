// Netflix Sync - servidor de salas (WebSocket)
// Solo retransmite eventos play/pausa/seek entre los miembros de una sala.
const http = require('http');
const { WebSocketServer } = require('ws');

const PORT = process.env.PORT || 8080;
const rooms = new Map(); // codigo -> Set<ws>

const server = http.createServer((req, res) => {
  res.writeHead(200, { 'Content-Type': 'text/plain' });
  res.end('Netflix Sync OK');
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
    if (room.size === 0) rooms.delete(ws.room);
    else broadcast(ws, { type: 'presence', event: 'leave', name: ws.name, count: room.size });
  }
  ws.room = null;
}

wss.on('connection', (ws) => {
  ws.isAlive = true;
  ws.on('pong', () => (ws.isAlive = true));

  ws.on('message', (raw) => {
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }

    if (msg.type === 'join' && typeof msg.room === 'string') {
      leave(ws);
      const code = msg.room.trim().toUpperCase().slice(0, 32);
      if (!code) return;
      ws.room = code;
      ws.name = String(msg.name || 'Invitado').slice(0, 24);
      if (!rooms.has(code)) rooms.set(code, new Set());
      rooms.get(code).add(ws);
      broadcast(ws, { type: 'presence', event: 'join', name: ws.name, count: rooms.get(code).size }, true);
      return;
    }

    if (!ws.room) return;
    if (['play', 'pause', 'seek', 'state', 'request_state'].includes(msg.type)) {
      broadcast(ws, {
        type: msg.type,
        time: Number(msg.time) || 0,
        paused: !!msg.paused,
        url: typeof msg.url === 'string' ? msg.url.slice(0, 200) : '',
        from: ws.name,
      });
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

server.listen(PORT, () => console.log(`Netflix Sync escuchando en puerto ${PORT}`));
