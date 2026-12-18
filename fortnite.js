// Datos de Fortnite para el compa IA (fuente: fortnite-api.com, API no oficial y gratis)
const CACHE_MS = 10 * 60 * 1000;
const cache = new Map();

async function getJson(url) {
  const hit = cache.get(url);
  if (hit && Date.now() - hit.at < CACHE_MS) return hit.data;
  const r = await fetch(url, { headers: { 'User-Agent': 'voz-compa-ia' } });
  if (!r.ok) throw new Error(`fortnite-api ${r.status}`);
  const data = (await r.json()).data;
  cache.set(url, { at: Date.now(), data });
  return data;
}

const norm = (s) => String(s || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();

function entryItems(e) {
  const out = [];
  for (const i of e.brItems || []) out.push({ nombre: i.name, tipo: i.type?.displayValue, rareza: i.rarity?.displayValue });
  for (const t of e.tracks || []) out.push({ nombre: `${t.title} (${t.artist})`, tipo: 'Pista de música' });
  for (const c of e.cars || []) out.push({ nombre: c.name, tipo: c.type?.displayValue || 'Vehículo' });
  for (const k of e.instruments || []) out.push({ nombre: k.name, tipo: k.type?.displayValue || 'Instrumento' });
  for (const k of e.legoKits || []) out.push({ nombre: k.name, tipo: 'LEGO' });
  return out;
}

async function tienda(buscar) {
  const data = await getJson('https://fortnite-api.com/v2/shop?language=es');
  const entries = data.entries.map((e) => ({
    paquete: e.bundle?.name || null,
    seccion: e.layout?.name?.trim() || null,
    precio_pavos: e.finalPrice,
    descuento: e.regularPrice > e.finalPrice ? e.regularPrice - e.finalPrice : 0,
    items: entryItems(e),
  })).filter((e) => e.items.length);

  if (buscar) {
    const q = norm(buscar);
    const found = entries.filter((e) => norm(e.paquete).includes(q) || e.items.some((i) => norm(i.nombre).includes(q)));
    return { fecha: data.date, buscado: buscar, esta_en_tienda: found.length > 0, resultados: found.slice(0, 10) };
  }

  // Resumen: primero los trajes (skins), luego el resto, sin repetir nombres
  const seen = new Set();
  const trajes = [], otros = [];
  for (const e of entries) {
    for (const i of e.items) {
      if (seen.has(i.nombre)) continue;
      seen.add(i.nombre);
      const line = { nombre: i.nombre, tipo: i.tipo, rareza: i.rareza, precio_pavos: e.precio_pavos, paquete: e.paquete, seccion: e.seccion };
      (i.tipo === 'Traje' ? trajes : otros).push(line);
    }
  }
  const secciones = [...new Set(entries.map((e) => e.seccion).filter(Boolean))];
  return {
    fecha: data.date,
    total_ofertas: entries.length,
    secciones_destacadas: secciones.slice(0, 15),
    trajes: trajes.slice(0, 40),
    otros_destacados: otros.slice(0, 20),
  };
}

async function caida() {
  const data = await getJson('https://fortnite-api.com/v1/map?language=es');
  const pois = data.pois.filter((p) => p.name && /POI\.Generic/i.test(p.id));
  const pool = pois.length ? pois : data.pois.filter((p) => p.name);
  const names = [...new Set(pool.map((p) => p.name))];
  const pick = names[Math.floor(Math.random() * names.length)];
  let alt = pick;
  if (names.length > 1) while (alt === pick) alt = names[Math.floor(Math.random() * names.length)];
  return { caer_en: pick, alternativa: alt, lugares_con_nombre: names };
}

async function handle(req, res, url) {
  const send = (code, obj) => {
    res.writeHead(code, { 'Content-Type': 'application/json; charset=utf-8', 'Access-Control-Allow-Origin': '*' });
    res.end(JSON.stringify(obj));
  };
  try {
    const params = new URL(req.url, 'http://x').searchParams;
    if (url === '/api/fortnite/tienda') return send(200, await tienda(params.get('buscar')));
    if (url === '/api/fortnite/caida') return send(200, await caida());
    send(404, { error: 'no encontrado' });
  } catch (e) {
    send(502, { error: 'No se pudo consultar Fortnite ahora mismo', detalle: e.message });
  }
}

module.exports = { handle };
