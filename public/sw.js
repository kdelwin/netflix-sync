// Service worker mínimo: permite instalar la app. Siempre va a la red (la llamada necesita conexión).
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
self.addEventListener('fetch', () => {});
