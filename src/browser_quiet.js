// Tells gx when an agent's action has had its effect, so it needn't always
// wait the longest an effect might take. browser.rs calls this as
//   (function (args) {...})({...})
// with {start: true} just before the action, then every few milliseconds
// until it's satisfied. It watches only while gx keeps asking: 2 seconds
// after the last call it takes everything it added off the page again.
//
// It answers {ready, body, seen, busy, idle}: whether the document is parsed
// and has something in it, whether anything visibly changed since the
// action, how many things are still under way, and for how many
// milliseconds nothing has happened. A page could make any of it up, which
// only changes how soon gx answers: gx has its own limits.
(function (args) {
  const now = () => performance.now();
  let w = window.__gxQuiet;
  if (w && args.start) { w.stop(); w = null; }

  if (!w) {
    const setTimer = window.setTimeout, clearTimer = window.clearTimeout;
    // On a page the action opened, everything counts, not just what's new.
    w = { from: args.fresh ? 0 : now(), last: now(), seen: false, timers: new Set(), stopper: 0 };
    const stir = () => { w.last = now(); };
    const change = () => { w.last = now(); w.seen = true; };
    const focus = (e) => {
      const t = e.target;
      if (args.focus || (t && (t.isContentEditable || /^(input|textarea|select)$/.test(t.localName)))) change();
    };

    // "Loading…" and the like, put up by the action, stand in for its real
    // effect. Often nothing else shows there's more to come: a page can't
    // tell that an import() is under way.
    w.standIns = new Set();
    const note = (node) => {
      const el = node.nodeType === 1 ? node : node.parentElement;
      if (el && w.standIns.size < 50 && w.standsIn(el)) w.standIns.add(el);
    };
    w.standsIn = (el) => {
      const parts = '[aria-busy="true"],[role="progressbar"],[class*="skeleton" i],[class*="spinner" i],[class*="loading" i]';
      if (el.matches(parts) || el.querySelector(parts)) return true;
      if (el.childElementCount > 5) return false;
      const text = el.textContent.trim();
      return text.length <= 80 && /(…|\.\.\.)$|\b(loading|saving|searching|submitting|sending|processing|please wait)\b/i.test(text);
    };
    const observer = new MutationObserver((records) => {
      change();
      for (const r of records.slice(0, 30)) {
        if (r.type !== 'childList') note(r.target);
        else if (r.addedNodes.length) [...r.addedNodes].slice(0, 5).forEach(note);
      }
    });
    // Not `style`: pages that animate by script change it all the time.
    observer.observe(document, {
      subtree: true, childList: true, characterData: true, attributes: true,
      attributeFilter: ['class', 'hidden', 'open', 'disabled', 'src', 'value', 'aria-expanded', 'aria-hidden', 'aria-selected', 'aria-busy'],
    });
    const listening = { capture: true, passive: true };
    const events = ['input', 'change', 'toggle', 'scroll'];
    for (const type of events) document.addEventListener(type, change, listening);
    document.addEventListener('focusin', focus, listening);

    // Short timers the action sets off (a debounce, a delayed redirect) are
    // part of it. Longer ones outlast the time gx gives an action anyway.
    const later = function (fn, delay, ...rest) {
      if (typeof fn !== 'function' || !(delay > 0 && delay <= 600)) return setTimer.apply(window, arguments);
      const id = setTimer.call(window, function () {
        w.timers.delete(id);
        stir();
        return fn.apply(this, arguments);
      }, delay, ...rest);
      w.timers.add(id);
      return id;
    };
    const cancel = function (id) { w.timers.delete(id); return clearTimer.apply(window, arguments); };
    window.setTimeout = later;
    window.clearTimeout = cancel;

    w.stop = () => {
      clearTimer.call(window, w.stopper);
      observer.disconnect();
      for (const type of events) document.removeEventListener(type, change, listening);
      document.removeEventListener('focusin', focus, listening);
      // Unless the page has put its own in since.
      if (window.setTimeout === later) window.setTimeout = setTimer;
      if (window.clearTimeout === cancel) window.clearTimeout = clearTimer;
      if (window.__gxQuiet === w) delete window.__gxQuiet;
    };
    w.keep = () => {
      clearTimer.call(window, w.stopper);
      w.stopper = setTimer.call(window, w.stop, 2000);
    };
    Object.defineProperty(window, '__gxQuiet', { value: w, configurable: true });
  }
  w.keep();

  let busy = w.timers.size;
  for (const el of w.standIns) {
    if (el.isConnected && w.standsIn(el)) busy += 1;
    else w.standIns.delete(el);
  }
  let last = w.last;

  const net = window.__gxNet && window.__gxNet.since && window.__gxNet.since(w.from);
  if (net) { busy += net.pending; last = Math.max(last, net.ended); }

  // Menus sliding open, and the spinners that came with the action. Ones
  // that were already spinning, or go on for long, say nothing about it.
  const moving = document.getAnimations ? document.getAnimations() : [];
  for (const a of moving.slice(0, 200)) {
    if (a.playState !== 'running' || !a.effect) continue;
    const end = a.effect.getComputedTiming().endTime;
    if (end === Infinity ? a.startTime === null || a.startTime >= w.from : end - (a.currentTime || 0) <= 1000) busy += 1;
  }

  // Scripts and stylesheets that haven't arrived. (If the browser has
  // stopped recording, they all look late, and gx waits as long as it can.)
  const waiting = [];
  for (const s of document.scripts) if (/^https?:/.test(s.src)) waiting.push(s.src);
  for (const l of document.querySelectorAll('link[rel~=modulepreload],link[rel~=stylesheet]')) {
    if (/^https?:/.test(l.href) && !l.disabled && !l.sheet && (!l.media || matchMedia(l.media).matches)) waiting.push(l.href);
  }
  if (waiting.length) {
    const arrived = new Set(performance.getEntriesByType('resource').map((e) => e.name));
    for (const url of waiting) if (!arrived.has(url.replace(/#.*/, ''))) busy += 1;
  }

  return {
    ready: document.readyState !== 'loading',
    body: !!document.body && document.body.childElementCount > 0,
    seen: w.seen,
    busy,
    idle: now() - last,
  };
})
