// Games against the computer on this device, for when there's no
// connection. The rules, the computer and the coach are the server's own
// Rust code built to WebAssembly (local/, /assets/cheese.wasm). Each game is
// kept in localStorage and plays through the same ports as the game socket,
// so the app draws it exactly like an online game.
//
// This file runs twice: on the page (CheeseLocal) and as the workers that
// do the slow thinking (the computer's moves, coach notes, hints), so the
// page never stalls.

(function () {
  // The build: the worker's own ?v=, or the page's meta tag.
  var VERSION = typeof document === "undefined"
    ? (self.location.search.match(/[?&]v=([^&]+)/) || [])[1] || "dev"
    : (document.querySelector('meta[name="cheese-build"]') || {}).content || "dev";
  var WASM = "/assets/cheese.wasm?v=" + VERSION;

  // ---- The wasm module: JSON in, JSON out.
  function load() {
    var env = { now_ms: function () { return Date.now(); }, random: Math.random };
    var got = fetch(WASM);
    var inst = WebAssembly.instantiateStreaming
      ? WebAssembly.instantiateStreaming(got, { env: env }).catch(function () {
          return fetch(WASM).then(function (r) { return r.arrayBuffer(); }).then(function (b) { return WebAssembly.instantiate(b, { env: env }); });
        })
      : got.then(function (r) { return r.arrayBuffer(); }).then(function (b) { return WebAssembly.instantiate(b, { env: env }); });
    return inst.then(function (r) {
      var x = r.instance.exports, enc = new TextEncoder(), dec = new TextDecoder();
      return function call(req) {
        var bytes = enc.encode(JSON.stringify(req));
        var ptr = x.alloc(bytes.length);
        new Uint8Array(x.memory.buffer, ptr, bytes.length).set(bytes);
        var out = x.call(ptr, bytes.length);
        return JSON.parse(dec.decode(new Uint8Array(x.memory.buffer, out, x.out_len())));
      };
    });
  }

  // ---- Worker side.
  if (typeof document === "undefined") {
    var ready = load();
    self.onmessage = function (e) {
      var id = e.data.id;
      ready
        .then(function (call) { self.postMessage({ id: id, res: call(e.data.req) }); })
        .catch(function (err) { self.postMessage({ id: id, res: { error: String(err) } }); });
    };
    return;
  }

  // ---- Page side.
  function worker() {
    var w = null, seq = 0, waiting = {};
    function start() {
      w = new Worker("/assets/local.js?v=" + VERSION);
      w.onmessage = function (e) { var f = waiting[e.data.id]; delete waiting[e.data.id]; if (f) f(e.data.res); };
    }
    return function (req) {
      if (!w) start();
      return new Promise(function (resolve) { seq += 1; waiting[seq] = resolve; w.postMessage({ id: seq, req: req }); });
    };
  }

  var KEY = "cheese-local-games";
  function all() {
    try { return JSON.parse(localStorage.getItem(KEY) || "{}") || {}; } catch (e) { return {}; }
  }
  function put(state) {
    var games = all();
    games[state.id] = state;
    // Keep the 40 most recent.
    var ids = Object.keys(games).sort(function (a, b) { return (games[b].updated || 0) - (games[a].updated || 0); });
    ids.slice(40).forEach(function (id) { delete games[id]; });
    try { localStorage.setItem(KEY, JSON.stringify(games)); } catch (e) {}
  }
  function get(id) { return all()[id] || null; }
  function drop(id) {
    var games = all();
    delete games[id];
    try { localStorage.setItem(KEY, JSON.stringify(games)); } catch (e) {}
  }

  // Uploaded games: local id -> the server's id, so old links still work.
  var SYNCED = "cheese-local-synced";
  function synced() {
    try { return JSON.parse(localStorage.getItem(SYNCED) || "{}") || {}; } catch (e) { return {}; }
  }
  function markSynced(local, remote) {
    var m = synced();
    m[local] = remote;
    var keys = Object.keys(m);
    keys.slice(0, Math.max(0, keys.length - 200)).forEach(function (k) { delete m[k]; });
    try { localStorage.setItem(SYNCED, JSON.stringify(m)); } catch (e) {}
  }

  self.CheeseLocal = function (app, shown) {
    var rules = null; // on the page: quick
    var rulesReady = load().then(function (call) { rules = call; return call; });
    var bot = worker(), coach = worker();
    var open = null; // the id of the local game on screen
    var pending = {}; // games being set up: id -> promise
    var thinking = {}; // game id -> moves the computer is thinking about
    var ranking = {}; // game id -> moves the coach is grading

    function show(res) {
      if (res.error && !res.view) { app.ports.wsMessage.send({ type: "error", message: res.error }); return; }
      if (res.view && open === res.view.id) { app.ports.wsMessage.send({ type: "state", game: res.view }); if (shown) shown(); }
      if (res.error) app.ports.wsMessage.send({ type: "error", message: res.error });
    }

    function sendList() {
      rulesReady.then(function (call) {
        var games = all();
        var list = Object.keys(games)
          .map(function (id) { return games[id]; })
          .sort(function (a, b) { return (b.updated || 0) - (a.updated || 0); })
          .map(function (s) { return call({ op: "summary", state: s }).summary; })
          .filter(Boolean);
        app.ports.localGames.send(list);
      });
    }

    function turn(s) { return s.moves.length % 2 === 0 ? "white" : "black"; }

    // The computer moves when it's its turn, after a beat.
    function botTurn(id) {
      var s = get(id);
      if (!s || s.status !== "active" || turn(s) === s.you) return;
      var key = s.moves.join(" ");
      if (thinking[id] === key) return;
      thinking[id] = key;
      var started = Date.now();
      bot({ op: "think", moves: s.moves, level: s.level }).then(function (r) {
        var wait = Math.max(0, 450 - (Date.now() - started));
        setTimeout(function () {
          if (thinking[id] === key) delete thinking[id];
          var now = get(id);
          if (!now || !r.uci) return;
          var res = rules({ op: "play", state: now, uci: r.uci, expect: s.moves });
          if (res.changed) { put(res.state); show(res); sendList(); rank(id); }
        }, wait);
      });
    }

    // On your turn in a coached game, the coach grades every move you could
    // make, so the board can show which are good.
    function rank(id) {
      var s = get(id);
      if (!s || !s.coach || s.status !== "active" || turn(s) !== s.you) return;
      if (s.ranks && s.ranks.ply === s.moves.length) return;
      var key = s.moves.join(" ");
      if (ranking[id] === key) return;
      ranking[id] = key;
      coach({ op: "ranks", moves: s.moves }).then(function (r) {
        if (ranking[id] === key) delete ranking[id];
        var now = get(id);
        if (!now || !r.ranks) return;
        var res = rules({ op: "setRanks", state: now, ranks: r.ranks, moves: s.moves });
        if (res.changed) { put(res.state); show(res); }
      });
    }

    function review(id, r) {
      coach({ op: "review", moves: r.moves, uci: r.uci }).then(function (n) {
        var s = get(id);
        if (!s || !n.note) return;
        var res = rules({ op: "addNote", state: s, note: n.note, line: r.moves.concat([r.uci]) });
        if (res.changed) { put(res.state); show(res); }
      });
    }

    function hint(id) {
      var s = get(id);
      if (!s) return;
      if (s.status !== "active" || turn(s) !== s.you) { show({ error: "Hints come on your move." }); return; }
      coach({ op: "hint", moves: s.moves }).then(function (h) {
        var now = get(id);
        if (!now || !h.hint) return;
        var res = rules({ op: "setHint", state: now, hint: h.hint, moves: s.moves });
        if (res.changed) { put(res.state); show(res); }
      });
    }

    // Back online: upload this device's games to your games on the server
    // (it replays them through the same rules). The game on screen waits
    // until you leave it.
    var syncing = false;
    function sync() {
      if (syncing || !navigator.onLine) return;
      var games = all();
      var ids = Object.keys(games).filter(function (id) { return id !== open; });
      if (!ids.length) return;
      syncing = true;
      var uploaded = 0;
      ids.reduce(function (chain, id) {
        return chain.then(function (go) {
          if (!go) return false;
          var s = games[id];
          return fetch("/rpc/importGame", {
            method: "POST",
            headers: { "content-type": "application/json" },
            credentials: "same-origin",
            body: JSON.stringify({ localId: s.id, level: s.level, you: s.you, coach: s.coach, moves: s.moves, status: s.status, reason: s.reason, notes: s.notes }),
          }).then(function (r) {
            if (r.status >= 500) return false; // try again later
            return r.json().catch(function () { return {}; }).then(function (body) {
              // A game the server refuses (4xx) can never get in: let it go.
              if (r.ok && body.id) markSynced(s.id, body.id);
              drop(s.id);
              uploaded += 1;
              return true;
            });
          }, function () { return false; });
        });
      }, Promise.resolve(true)).then(function () {
        syncing = false;
        if (uploaded) sendList();
      });
    }

    sendList();
    sync();
    addEventListener("online", sync);
    document.addEventListener("visibilitychange", function () { if (document.visibilityState === "visible") sync(); });

    return {
      sync: sync,
      isLocal: function (id) { return /^local-/.test(id); },

      create: function (opts) {
        pending[opts.id] = rulesReady.then(function (call) {
          var res = call({ op: "new", id: opts.id, level: opts.level, color: opts.color, coach: opts.coach, name: opts.name });
          if (res.state) put(res.state);
          delete pending[opts.id];
          sendList();
        });
      },

      open: function (id) {
        open = id;
        sync();
        Promise.resolve(pending[id]).then(function () { return rulesReady; }).then(function (call) {
          if (open !== id) return;
          var s = get(id);
          app.ports.wsStatus.send(true);
          var moved = synced()[id];
          if (!s && moved) { location.replace("/g/" + moved); return; }
          if (!s) { app.ports.wsMessage.send({ type: "error", message: "That game isn't on this device." }); return; }
          show(call({ op: "view", state: s }));
          botTurn(id);
          rank(id);
        }).catch(function () {
          app.ports.wsMessage.send({ type: "error", message: "Couldn't load the computer. Open Cheese once online first." });
        });
      },

      close: function () { open = null; sync(); },

      send: function (msg) {
        var id = open;
        var s = id && get(id);
        if (!s || !rules) return;
        if (msg.type === "hint") return hint(id);
        if (msg.type === "chat" || msg.type === "typing" || msg.type === "join") return;
        var res = rules({ op: "act", state: s, action: msg });
        if (res.state) put(res.state);
        if (res.created) put(res.created);
        show(res);
        if (res.review) review(id, res.review);
        if (!res.error) { botTurn(id); rank(id); sendList(); }
      },
    };
  };
})();
