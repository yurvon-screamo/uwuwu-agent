// Service worker веб-UI (#2376): network-first для шелла,
// офлайн-фолбэк в кэш. API, логин и прочие серверные пути не трогаем.
const CACHE = "uwuwu-v1";
const SHELL = [
  "/index.html",
  "/uwuwu_ui.js",
  "/uwuwu_ui_bg.wasm",
  "/manifest.webmanifest",
  "/icon-192.png",
  "/icon-512.png",
  "/icon-maskable-512.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(SHELL))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const key of await caches.keys()) {
        if (key !== CACHE) await caches.delete(key);
      }
      await self.clients.claim();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (event.request.method !== "GET") return;
  if (
    url.pathname.startsWith("/api/") ||
    url.pathname === "/login" ||
    url.pathname === "/health" ||
    url.pathname.startsWith("/wiki/")
  ) {
    return;
  }
  if (!SHELL.includes(url.pathname) && url.pathname !== "/") return;
  event.respondWith(
    (async () => {
      try {
        const res = await fetch(event.request);
        if (res.ok && !res.redirected) {
          const cache = await caches.open(CACHE);
          cache.put(event.request, res.clone());
        }
        return res;
      } catch (err) {
        const hit = await caches.match(event.request, { ignoreSearch: true });
        if (hit) return hit;
        if (event.request.mode === "navigate") {
          const shell = await caches.match("/index.html");
          if (shell) return shell;
        }
        throw err;
      }
    })(),
  );
});
