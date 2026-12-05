// Keeps Cheese on this device so it opens with no connection, and games
// against the computer (static/local.js) play offline. Registered as
// /sw.js?v=<build>: a new deploy is a new worker that caches the new build.
//
// Pages: network first, the cached app when offline. Assets: from the cache
// (they're versioned or never change). The API and game sockets aren't
// touched: online games need the server.

var BUILD = (self.location.search.match(/[?&]v=([^&]+)/) || [])[1] || "dev";
var CACHE = "cheese";
// Keep in step with static/pieces/.
var SETS = ["abstract", "blocks", "celtic", "cheese", "classic", "crystal", "glyphs", "papercut", "storybook", "toybox"];
var PIECES = ["wK", "wQ", "wR", "wB", "wN", "wP", "bK", "bQ", "bR", "bB", "bN", "bP"];
var FONTS = /^https:\/\/fonts\.(googleapis|gstatic)\.com\//;

var APP = ["/", "app.css", "main.js", "local.js", "cheese.wasm"].map(function (f, i) {
  return i === 0 ? f : "/assets/" + f + "?v=" + BUILD;
}).concat(["/assets/icon.svg", "/assets/icon-180.png", "/assets/icon-192.png", "/assets/icon-512.png",
  "/assets/icon-maskable-512.png", "/assets/manifest.webmanifest", "/apple-touch-icon.png"]);

self.addEventListener("install", function (e) {
  e.waitUntil(
    caches.open(CACHE).then(function (c) {
      // The app must all be there; pieces and fonts are best effort.
      var extras = [];
      SETS.forEach(function (s) { PIECES.forEach(function (p) { extras.push("/assets/pieces/" + s + "/" + p + ".svg"); }); });
      return c.addAll(APP.map(function (u) { return new Request(u, { cache: "reload" }); })).then(function () {
        return Promise.all(extras.map(function (u) {
          return c.match(u).then(function (hit) { return hit || c.add(u).catch(function () {}); });
        }));
      });
    }).then(function () { return self.skipWaiting(); })
  );
});

// Drop other builds' files.
self.addEventListener("activate", function (e) {
  e.waitUntil(
    caches.open(CACHE).then(function (c) {
      return c.keys().then(function (reqs) {
        return Promise.all(reqs.map(function (r) {
          var u = new URL(r.url);
          var v = u.searchParams.get("v");
          return v && v !== BUILD ? c.delete(r) : null;
        }));
      });
    }).then(function () { return self.clients.claim(); })
  );
});

self.addEventListener("fetch", function (e) {
  var req = e.request;
  if (req.method !== "GET") return;
  var url = new URL(req.url);

  if (req.mode === "navigate" && url.origin === self.location.origin) {
    e.respondWith(
      fetch(req).then(function (res) {
        // The newest page is the offline page (it names the current build).
        if (res.ok && (url.pathname === "/" || url.pathname.indexOf("/g/") === 0)) {
          var copy = res.clone();
          caches.open(CACHE).then(function (c) { c.put("/", copy); });
        }
        return res;
      }).catch(function () {
        return caches.match("/").then(function (hit) { return hit || Response.error(); });
      })
    );
    return;
  }

  var asset = url.origin === self.location.origin && url.pathname.indexOf("/assets/") === 0;
  if (asset || FONTS.test(req.url)) {
    e.respondWith(
      caches.match(req).then(function (hit) {
        if (hit) return hit;
        return fetch(req).then(function (res) {
          if (res.ok || res.type === "opaque") {
            var copy = res.clone();
            caches.open(CACHE).then(function (c) { c.put(req, copy); });
          }
          return res;
        });
      })
    );
  }
});
