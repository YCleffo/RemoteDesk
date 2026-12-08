/* Static offline response only; no application or user data is cached. */
const OFFLINE = '<!doctype html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="theme-color" content="#0c111b"><title>RemoteDesk — нет связи</title><style>html{color-scheme:dark;font:16px/1.6 system-ui,sans-serif;background:#0c111b;color:#e8edf7}body{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;box-sizing:border-box}main{max-width:440px}p{color:#a7b3c9}a{display:inline-block;color:#fff;background:#435bd1;padding:12px 20px;border-radius:10px;text-decoration:none}a:focus-visible{outline:2px solid #aebeff;outline-offset:3px}</style></head><body><main><strong>RemoteDesk</strong><h1>Нет подключения</h1><p>Для входа, проверки устройств и удалённых сессий требуется доступ к серверу. Данные аккаунта не сохранены для автономного просмотра.</p><a href="/">Повторить подключение</a></main></body></html>';
self.addEventListener('activate', event => {
  event.waitUntil(self.clients.claim());
});
self.addEventListener('fetch', event => {
  const url = new URL(event.request.url);
  // Only root document navigation; all APIs, assets and mutations bypass SW.
  if (event.request.method !== 'GET' || event.request.mode !== 'navigate' ||
      url.origin !== self.location.origin || url.pathname !== '/' || url.search) return;
  event.respondWith((async () => {
    try { return await fetch(event.request, {cache:'no-store'}); }
    catch {
      return new Response(OFFLINE, {status:503, headers:{
        'Content-Type':'text/html; charset=utf-8',
        'Cache-Control':'no-store',
        'Content-Security-Policy':"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'"
      }});
    }
  })());
});
