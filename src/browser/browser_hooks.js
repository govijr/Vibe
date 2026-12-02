// Runs in every page's top frame before its own scripts; see PAGE_HOOKS in
// browser.rs. It must never break or slow the page: everything it copies,
// reads or reports has a limit.
(() => {
  if (window.__gxHooked) return; window.__gxHooked = true;
  // gx's own channel on macOS, which knows the page's frame from an ad's; wry's elsewhere.
  const handlers = window.webkit && window.webkit.messageHandlers;
  const ipc = (handlers && handlers.gx) || window.ipc;
  const post = (m) => { try { ipc.postMessage(JSON.stringify(m)); } catch (_) {} };

  // Logs and requests: sent in bunches, and only so many a second.
  const TEXT = 2000, BODY = 200000, BODIES = 2000000, PER_SECOND = 200, BUNCH = 50;
  let bunch = [], windowStart = 0, sent = 0, dropped = 0;
  const flush = () => { const out = bunch; bunch = []; if (out.length) post(out); };
  const add = (m) => {
    bunch.push(m);
    if (bunch.length === 1) Promise.resolve().then(flush);
    else if (bunch.length >= BUNCH) flush();
  };
  // Asked before building a report, so one that won't be sent costs nothing.
  const room = () => {
    const now = performance.now();
    if (now - windowStart >= 1000) {
      const missed = dropped;
      windowStart = now; sent = 0; dropped = 0;
      if (missed) add({ k: 'log', level: 'warning', source: 'gx', text: missed + ' more messages came too fast to keep' });
    }
    if (sent >= PER_SECOND) { dropped += 1; return false; }
    sent += 1;
    return true;
  };
  const cut = (s, n) => (s.length > n ? s.slice(0, n) : s);

  // A value as text, like JSON but stopping at TEXT characters or 200 values,
  // so logging a huge object doesn't walk all of it.
  const show = (value) => {
    let left = TEXT, values = 200, out = '';
    const above = [];
    const put = (s) => { out += cut(s, Math.max(0, left)); left -= s.length; };
    const walk = (x) => {
      if (left <= 0 || --values < 0) { if (left > 0) put('…'); return; }
      if (typeof x === 'string') { put(JSON.stringify(cut(x, left))); return; }
      if (typeof x === 'function') { put('function ' + (x.name || '')); return; }
      if (!x || typeof x !== 'object') { put(String(x)); return; }
      if (x instanceof Error) { put(String(x.stack || x)); return; }
      if (x instanceof Date || x instanceof RegExp) { put(String(x)); return; }
      if (x instanceof Node) { put('<' + x.nodeName.toLowerCase() + (x.id ? '#' + x.id : '') + '>'); return; }
      if (x instanceof Map || x instanceof Set) { put(x.constructor.name + '(' + x.size + ')'); return; }
      if (above.includes(x)) { put('[circular]'); return; }
      above.push(x);
      let first = true;
      const comma = () => { if (!first) put(','); first = false; };
      if (Array.isArray(x) || ArrayBuffer.isView(x)) {
        put('[');
        for (let i = 0; i < (x.length || 0) && left > 0 && values > 0; i++) { comma(); walk(x[i]); }
        put(']');
      } else {
        put('{');
        for (const key in x) {
          if (left <= 0 || values <= 0) break;
          if (!Object.prototype.hasOwnProperty.call(x, key)) continue;
          comma(); put(JSON.stringify(cut(key, 200)) + ':'); walk(x[key]);
        }
        put('}');
      }
      above.pop();
    };
    try { walk(value); } catch (_) { put('[unreadable]'); }
    return out;
  };
  const text = (x) => {
    try {
      if (x && x.stack) return cut(String(x.stack), TEXT);
      return x && typeof x === 'object' ? show(x) : cut(String(x), TEXT);
    } catch (_) { return '[unreadable]'; }
  };
  const say = (level, source, make) => {
    if (room()) add({ k: 'log', level, source, text: cut(String(make()), TEXT) });
  };
  const net = (m) => {
    // A request's end always goes with its start, or it would look stuck.
    if (m.ph !== 'end' && !room()) return false;
    add(Object.assign({ k: 'net' }, m));
    return true;
  };

  addEventListener('mousedown', () => post({ k: 'focus' }), true);
  addEventListener('focusin', () => post({ k: 'focus' }), true);
  for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
    const orig = console[level];
    console[level] = function (...a) {
      try { say(level === 'warn' ? 'warning' : level, 'console', () => a.slice(0, 20).map(text).join(' ')); } catch (_) {}
      return orig.apply(this, a);
    };
  }
  addEventListener('error', (e) => {
    const el = e.target;
    if (el && el !== window && (el.src || el.href)) { say('error', 'network', () => 'Failed to load ' + cut(String(el.src || el.href), TEXT)); return; }
    say('error', 'exception', () => (e.error && e.error.stack) || e.message || 'Uncaught error');
  }, true);
  addEventListener('unhandledrejection', (e) => say('error', 'exception', () => 'Unhandled rejection: ' + text(e.reason)));
  addEventListener('securitypolicyviolation', (e) => say('error', 'security', () => 'Blocked ' + e.blockedURI + ' (' + e.violatedDirective + ')'));

  // Only that the address changed: gx asks the web view what it is.
  let moving = false;
  const moved = () => {
    if (moving) return;
    moving = true;
    Promise.resolve().then(() => { moving = false; post({ k: 'url' }); });
  };
  for (const f of ['pushState', 'replaceState']) {
    const orig = history[f];
    history[f] = function (...a) { const r = orig.apply(this, a); moved(); return r; };
  }
  addEventListener('popstate', moved);
  addEventListener('hashchange', moved);

  let n = 0, kept = 0;
  const bodies = new Map();
  const keep = (id, body) => {
    // A slice can keep the whole string it came from alive, so copy it.
    if (body.length > BODY) body = new TextDecoder().decode(new TextEncoder().encode(body.slice(0, BODY)));
    bodies.set(id, body);
    kept += body.length;
    while (bodies.size > 40 || kept > BODIES) {
      const [oldest, old] = bodies.entries().next().value;
      bodies.delete(oldest);
      kept -= old.length;
    }
  };
  // When each request under way began, for browser_quiet.js.
  const underWay = new Map();
  let ended = 0;
  const finished = (id) => { underWay.delete(id); ended = performance.now(); };
  const since = (t) => {
    let pending = 0;
    for (const start of underWay.values()) if (start >= t) pending += 1;
    return { pending, ended: ended >= t ? ended : 0 };
  };
  Object.defineProperty(window, '__gxNet', { value: { body: (id) => (bodies.has(id) ? bodies.get(id) : null), since } });
  const mimeOf = (type) => (type || '').split(';')[0].trim().toLowerCase();
  const textual = (mime) => /json|text|javascript|xml|html|css|form/.test(mime) && !/event-stream|ndjson|grpc/.test(mime);
  const abs = (u) => {
    const s = String(u);
    if (s.length > TEXT) return cut(s, TEXT);
    try { return cut(new URL(s, location.href).href, TEXT); } catch (_) { return s; }
  };

  // Read the start of a response's copy, then let go of it. The copy holds
  // on to whatever it hasn't read, so it's never left open past the limit.
  const readStart = async (id, response) => {
    const body = response.clone().body;
    if (!body) return;
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let got = '', bytes = 0;
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        const part = value.length > BODY - bytes ? value.subarray(0, BODY - bytes) : value;
        bytes += part.length;
        got += decoder.decode(part, { stream: true });
        if (bytes >= BODY) break;
      }
    } finally {
      reader.cancel().catch(() => {});
    }
    keep(id, got);
  };

  const fetch0 = window.fetch;
  if (fetch0) window.fetch = function (input, init) {
    const id = ++n, t0 = performance.now();
    let told = false;
    try {
      const method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
      told = net({ ph: 'start', id, method: cut(method, 20), url: abs(typeof input === 'string' ? input : (input && input.url) || input), type: 'fetch' });
    } catch (_) {}
    const result = fetch0.apply(this, arguments);
    underWay.set(id, t0);
    const end = () => finished(id);
    if (!told) { result.then(end, end); return result; }
    return result.then((r) => {
      end();
      try {
        const mime = mimeOf(r.headers.get('content-type'));
        net({ ph: 'end', id, status: r.status, mime, ms: performance.now() - t0, bytes: +r.headers.get('content-length') || null });
        if (textual(mime)) readStart(id, r).catch(() => {});
      } catch (_) {}
      return r;
    }, (e) => {
      end();
      net({ ph: 'end', id, error: cut(String((e && e.message) || e), TEXT), ms: performance.now() - t0 });
      throw e;
    });
  };

  const X = XMLHttpRequest.prototype, open0 = X.open, send0 = X.send;
  X.open = function (method, url) {
    try { this.__gx = { method: cut(String(method || 'GET').toUpperCase(), 20), url: abs(url) }; } catch (_) {}
    return open0.apply(this, arguments);
  };
  X.send = function () {
    const q = this.__gx;
    const id = q ? ++n : 0, t0 = performance.now();
    if (q) {
      underWay.set(id, t0);
      this.addEventListener('loadend', () => finished(id), { once: true });
    }
    if (q && net({ ph: 'start', id, method: q.method, url: q.url, type: 'xhr' })) {
      this.addEventListener('loadend', () => {
        const mime = mimeOf(this.getResponseHeader('content-type'));
        net({ ph: 'end', id, status: this.status, mime, ms: performance.now() - t0,
              error: this.status ? undefined : 'no response', bytes: +this.getResponseHeader('content-length') || null });
        if (textual(mime) && (this.responseType === '' || this.responseType === 'text')) keep(id, this.responseText || '');
      }, { once: true });
    }
    try { return send0.apply(this, arguments); } catch (e) { if (q) finished(id); throw e; }
  };

  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        if (e.initiatorType === 'fetch' || e.initiatorType === 'xmlhttprequest') continue;
        net({ ph: 'res', url: cut(e.name, TEXT), type: e.initiatorType, status: e.responseStatus || null, ms: e.duration, bytes: e.transferSize || null });
      }
    }).observe({ type: 'resource', buffered: true });
  } catch (_) {}
  addEventListener('load', () => {
    const d = performance.getEntriesByType('navigation')[0];
    if (d) net({ ph: 'res', url: cut(d.name, TEXT), type: 'document', status: d.responseStatus || null, ms: d.duration, bytes: d.transferSize || null });
  }, { once: true });
})();
