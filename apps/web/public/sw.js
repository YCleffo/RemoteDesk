/* Static offline response only; no application or user data is cached. */
const OFFLINE = `<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <meta name="theme-color" media="(prefers-color-scheme: light)" content="#f3f6fb">
  <meta name="theme-color" media="(prefers-color-scheme: dark)" content="#0c111b">
  <title>RemoteDesk — нет связи</title>
  <style>
    html { color-scheme: dark; font: 16px/1.55 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif; background: #0c111b; color: #e7edf6 }
    body { margin: 0; min-block-size: 100dvh; display: grid; place-items: center; padding: max(24px,env(safe-area-inset-top)) max(24px,env(safe-area-inset-right)) max(24px,env(safe-area-inset-bottom)) max(24px,env(safe-area-inset-left)); box-sizing: border-box }
    main { max-width: 440px }
    p { color: #a7b4c9 }
    a { display: inline-block; color: white; background: #435bd1; padding: 12px 20px; border-radius: 8px; text-decoration: none }
    a:focus-visible { outline: 2px solid currentColor; outline-offset: -4px }
    @media (prefers-color-scheme: light) {
      html { color-scheme: light; background: #f3f6fb; color: #162036 }
      p { color: #485979 }
      a { background: #3952c8 }
    }
  </style>
</head>
<body>
  <main>
    <strong>RemoteDesk</strong>
    <h1>Нет подключения</h1>
    <p>Для входа и доступа к устройствам требуется связь с сервером. Данные аккаунта недоступны без сети.</p>
    <a href="/">Повторить подключение</a>
  </main>
</body>
</html>`;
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
