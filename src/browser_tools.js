// Page-side code for gx's browser tools. browser_mcp.rs wraps this file as
//   (function (tool, args) { <this file>; return run(tool, args); })("find", {...})
// and runs it in the page. Each tool returns a string; `find` returns
// {text, next} so gx can keep ref numbers unique across pages.
//
// Refs: every element browser_find lists gets a number that stays the same
// for as long as that element is on the page. Numbers are never reused, not
// even after a navigation (gx passes `base`, the next free number), so a ref
// from an old page fails loudly instead of hitting some other element.

const R = window.__gxRefs || (window.__gxRefs = {
  first: Math.max(1, args.base || 1),
  next: Math.max(1, args.base || 1),
  byId: new Map(),      // ref -> {ref: WeakRef<Element>, kind, name}
  ids: new WeakMap(),   // Element -> ref
  seen: new WeakSet(),  // elements already listed, for only_new
});
if (args.base > R.next) R.next = args.base;

const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
const cut = (s, n) => (s.length > n ? s.slice(0, n - 1) + '…' : s);

const ROLES = new Set([
  'button', 'link', 'tab', 'menuitem', 'menuitemcheckbox', 'menuitemradio', 'checkbox', 'radio',
  'switch', 'option', 'combobox', 'textbox', 'searchbox', 'slider', 'spinbutton', 'treeitem',
]);
const SKIP = new Set(['script', 'style', 'noscript', 'template', 'head', 'svg', 'math', 'link', 'meta']);

function roleOf(el) {
  const role = (el.getAttribute('role') || '').split(/\s+/)[0];
  if (ROLES.has(role)) return role;
  const tag = el.localName;
  if (tag === 'a') return el.hasAttribute('href') ? 'link' : null;
  if (tag === 'button') return 'button';
  if (tag === 'summary') return 'button';
  if (tag === 'select') return el.multiple ? 'listbox' : 'combobox';
  if (tag === 'textarea') return 'textbox';
  if (tag === 'input') {
    const t = (el.type || 'text').toLowerCase();
    if (t === 'hidden') return null;
    if (t === 'checkbox' || t === 'radio') return t;
    if (t === 'range') return 'slider';
    if (t === 'number') return 'spinbutton';
    if (t === 'search') return 'searchbox';
    if (['button', 'submit', 'reset', 'image'].includes(t)) return 'button';
    if (['file', 'color', 'date', 'datetime-local', 'month', 'week', 'time'].includes(t)) return t === 'file' ? 'file input' : t + ' input';
    return 'textbox';
  }
  if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return 'textbox';
  return null;
}

function byIds(el, attr) {
  const ids = el.getAttribute(attr);
  if (!ids) return '';
  const root = el.getRootNode();
  return clean(ids.split(/\s+/).map((id) => {
    const n = (root.getElementById && root.getElementById(id)) || el.ownerDocument.getElementById(id);
    return n ? n.innerText || n.textContent : '';
  }).join(' '));
}

function nameOf(el) {
  let n = byIds(el, 'aria-labelledby') || clean(el.getAttribute('aria-label'));
  if (n) return n;
  const tag = el.localName;
  if (tag === 'input' || tag === 'textarea' || tag === 'select') {
    const t = (el.type || '').toLowerCase();
    if (['button', 'submit', 'reset'].includes(t)) return clean(el.value) || t;
    if (t === 'image') return clean(el.alt) || 'submit';
    if (el.labels && el.labels.length) {
      n = clean([...el.labels].map((l) => {
        // A label's text without the text of the control inside it.
        const c = l.cloneNode(true);
        c.querySelectorAll('input,select,textarea').forEach((x) => x.remove());
        return c.textContent;
      }).join(' '));
      if (n) return n;
    }
    return clean(el.placeholder) || clean(el.title) || '';
  }
  n = clean(el.innerText);
  if (n) return n;
  const inner = el.querySelector && el.querySelector('[aria-label], img[alt], svg title, [title]');
  if (inner) n = clean(inner.getAttribute('aria-label') || inner.getAttribute('alt') || inner.getAttribute('title') || inner.textContent);
  return n || clean(el.title) || clean(el.textContent);
}

/** Something to tell apart controls that have no name: test id, id, name or class. */
function hintOf(el) {
  const v = el.getAttribute('data-testid') || el.getAttribute('data-test') || el.id || el.getAttribute('name')
    || (typeof el.className === 'string' ? el.className.split(/\s+/).filter(Boolean).slice(0, 2).join('.') : '');
  return v ? cut(v, 40) : '';
}

function disabled(el) {
  return !!(el.disabled || el.getAttribute('aria-disabled') === 'true' || (el.closest && el.closest('fieldset:disabled')));
}

function statesOf(el, role) {
  const s = [];
  if (disabled(el)) s.push('disabled');
  const doc = el.ownerDocument;
  if (doc.activeElement === el) s.push('focused');
  if (role === 'checkbox' || role === 'radio' || role === 'switch' || role === 'menuitemcheckbox' || role === 'menuitemradio') {
    const c = el.localName === 'input' ? el.checked : el.getAttribute('aria-checked') === 'true';
    s.push(c ? 'checked' : 'unchecked');
  }
  for (const a of ['expanded', 'pressed', 'selected']) {
    const v = el.getAttribute('aria-' + a);
    if (v === 'true') s.push(a);
    else if (v === 'false' && a === 'expanded') s.push('collapsed');
  }
  if (el.required || el.getAttribute('aria-required') === 'true') s.push('required');
  if (el.readOnly) s.push('readonly');
  const tag = el.localName;
  if (tag === 'select') {
    const picked = [...el.selectedOptions].map((o) => clean(o.text)).join(', ');
    s.push('value="' + cut(picked, 60) + '"');
  } else if (tag === 'input' || tag === 'textarea') {
    const t = (el.type || '').toLowerCase();
    if (!['button', 'submit', 'reset', 'image', 'checkbox', 'radio'].includes(t) && el.value) {
      s.push('value="' + (t === 'password' ? '•••' : cut(clean(el.value), 60)) + '"');
    }
    if (t && !['text', 'textarea', 'search', 'number', 'range', 'checkbox', 'radio', 'button', 'submit', 'reset', 'image'].includes(t)) s.push('type=' + t);
  }
  return s;
}

function dialogOf(el) {
  for (let n = el; n; n = n.parentElement || (n.getRootNode() && n.getRootNode().host)) {
    if ((n.localName === 'dialog' && n.open) || ['dialog', 'alertdialog'].includes(n.getAttribute && n.getAttribute('role')) || (n.getAttribute && n.getAttribute('aria-modal') === 'true')) return n;
  }
  return null;
}

/**
 * Every visible control on the page, in document order: open shadow roots
 * and same-origin frames included. Cross-origin frames come back as notes.
 */
function collect() {
  const found = [];
  const notes = [];
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const visitOne = (el, pointerAbove, inControl) => {
    const tag = el.localName;
    if (SKIP.has(tag) || el.hidden || el.inert || el.getAttribute('aria-hidden') === 'true') return;
    const style = getComputedStyle(el);
    if (style.display === 'none') return;
    const pointer = style.cursor === 'pointer';
    let role = roleOf(el);
    // Clickable divs: a pointer cursor that starts here rather than being
    // inherited, or an onclick handler. A label stands in for its control
    // only when the control itself is invisible (custom checkboxes).
    if (!role && !inControl && ((pointer && !pointerAbove) || el.hasAttribute('onclick'))) {
      if (!(tag === 'label' && el.control && visible(el.control))) role = 'clickable';
    }
    if (role && style.visibility !== 'hidden' && visible(el)) found.push({ el, role });
    if (tag === 'iframe' || tag === 'frame') {
      let doc = null;
      try { doc = el.contentDocument; } catch (_) {}
      if (doc && doc.documentElement) visit(doc.documentElement, false, false);
      else if (el.src) notes.push('Frame from another site, not listed: ' + el.src + ' (open it with browser_open to use it)');
      return;
    }
    const below = inControl || (!!role && role !== 'clickable');
    if (el.shadowRoot) visit(el.shadowRoot, pointer, below);
    visit(el, pointer, below);
  };
  const visit = (parent, pointerAbove, inControl) => {
    for (let el = parent.firstElementChild; el; el = el.nextElementSibling) visitOne(el, pointerAbove, inControl);
  };
  // From <html>, not <body>: some sites put popups straight under it.
  visit(document.documentElement, false, false);
  return { found, notes };
}

function register(el, role, name) {
  let id = R.ids.get(el);
  if (!id) {
    id = R.next++;
    R.ids.set(el, id);
  }
  R.byId.set(id, { ref: new WeakRef(el), role, name });
  return id;
}

function describe(el) {
  const role = roleOf(el) || el.localName;
  const name = cut(nameOf(el), 60);
  if (name) return role + ' "' + name + '"';
  const hint = hintOf(el);
  return hint ? role + ' (' + hint + ')' : role;
}

/** Resolve only the original element. Rerendered controls need a fresh observation. */
function resolve(raw) {
  const ref = Number(String(raw).replace(/^\D+/, ''));
  if (!ref) throw 'give the ref number from browser_find';
  if (ref < R.first) throw 'ref ' + ref + ' is from an earlier page. Call browser_find again.';
  const e = R.byId.get(ref);
  if (!e) throw 'no element with ref ' + ref + '. Call browser_find again.';
  const el = e.ref.deref();
  if (el && el.isConnected) return el;
  throw 'ref ' + ref + ' (' + e.role + ' "' + cut(e.name, 40) + '") is no longer on the page. Call browser_find again.';
}

/** Is `n` inside `el`, looking through shadow roots? */
function within(n, el) {
  for (; n; n = n.parentNode || n.host) if (n === el) return true;
  return false;
}

/** The element for a ref, checked and scrolled into view, ready to click. */
function actionable(ref, force) {
  const el = resolve(ref);
  if (disabled(el)) throw describe(el) + ' is disabled';
  el.scrollIntoView({ block: 'center', inline: 'center' });
  if (!force) {
    const { local } = centre(el);
    const root = el.getRootNode();
    const hit = (root.elementFromPoint ? root : el.ownerDocument).elementFromPoint(local.x, local.y);
    const ok = !hit || within(hit, el) || within(el, hit) || (el.labels && [...el.labels].some((l) => within(hit, l)));
    if (!ok) throw describe(el) + ' is covered by ' + describe(hit) + '. Close or dismiss that first, or pass force: true.';
  }
  return el;
}

/**
 * Where to click: near the element's left middle (long links wrap), in its
 * own frame's coordinates and in the top page's, which is what gx needs.
 */
function centre(el) {
  const r = el.getBoundingClientRect();
  const local = { x: r.left + Math.min(r.width / 2, 20), y: r.top + r.height / 2 };
  const top = { ...local };
  let w = el.ownerDocument.defaultView;
  for (; w && w.frameElement; w = w.parent) {
    const f = w.frameElement;
    const fr = f.getBoundingClientRect();
    top.x += fr.left + f.clientLeft;
    top.y += fr.top + f.clientTop;
  }
  const offscreen = top.x < 0 || top.y < 0 || top.x > window.innerWidth || top.y > window.innerHeight;
  return { local, top, offscreen };
}

/** Watch for real pointer events reaching `el`, so `verify` can tell if gx's click landed. */
function arm(el) {
  R.probe = { el, hit: false, clicked: false };
  const doc = el.ownerDocument;
  R.armed = R.armed || new WeakSet();
  if (R.armed.has(doc)) return;
  R.armed.add(doc);
  const note = (e) => {
    const p = R.probe;
    if (p && e.isTrusted && within(e.composedPath()[0] || e.target, p.el)) {
      p.hit = true;
      if (e.type === 'click') p.clicked = true;
    }
  };
  for (const type of ['pointerdown', 'mousedown', 'click']) doc.addEventListener(type, note, true);
}

/** A click made of script events, for when real input can't reach the page. */
function scriptClick(el, x, y) {
  const win = el.ownerDocument.defaultView;
  const at = { bubbles: true, cancelable: true, composed: true, view: win, clientX: x, clientY: y, button: 0 };
  const ptr = { ...at, pointerId: 1, pointerType: 'mouse', isPrimary: true };
  const P = win.PointerEvent || win.MouseEvent;
  el.dispatchEvent(new P('pointerover', ptr));
  el.dispatchEvent(new win.MouseEvent('mouseover', at));
  const down = el.dispatchEvent(new P('pointerdown', { ...ptr, buttons: 1 }));
  if (down && el.dispatchEvent(new win.MouseEvent('mousedown', { ...at, buttons: 1, detail: 1 })) && el.focus) {
    el.focus({ preventScroll: true });
  }
  el.dispatchEvent(new P('pointerup', ptr));
  el.dispatchEvent(new win.MouseEvent('mouseup', { ...at, detail: 1 }));
  el.dispatchEvent(new win.MouseEvent('click', { ...at, detail: 1 }));
}

function fire(el) {
  el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
  el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
}

/** Set a field's value through the native setter, so frameworks like React see it. */
function setValue(el, text) {
  const win = el.ownerDocument.defaultView;
  const proto = el.localName === 'textarea' ? win.HTMLTextAreaElement.prototype : win.HTMLInputElement.prototype;
  const desc = Object.getOwnPropertyDescriptor(proto, 'value');
  if (desc && desc.set) desc.set.call(el, text); else el.value = text;
  fire(el);
}

const tools = {
  read(args) {
    const max = Math.max(1, Math.min(50000, Number(args.max_chars) || 20000));
    const text = (document.body ? document.body.innerText : '').replace(/\n{3,}/g, '\n\n').trim();
    const body = text.length > max ? text.slice(0, max) + '\n… (' + (text.length - max) + ' more characters)' : text;
    return 'URL: ' + location.href + '\nTitle: ' + document.title + '\n\n' + body;
  },

  find(args) {
    const q = clean(args.query).toLowerCase();
    const { found, notes } = collect();
    const lines = [];
    let shown = 0;
    let skipped = 0;
    let dialog = null;
    for (const { el, role } of found) {
      const name = nameOf(el);
      if (q && !(name.toLowerCase().includes(q) || hintOf(el).toLowerCase().includes(q))) continue;
      if (args.only_new && R.seen.has(el)) continue;
      if (shown >= 200) { skipped += 1; continue; }
      shown += 1;
      R.seen.add(el);
      const id = register(el, role, name);
      const d = dialogOf(el);
      if (d !== dialog) {
        lines.push(d ? '— in dialog "' + cut(nameOf(d), 60) + '" —' : '— page —');
        dialog = d;
      }
      let line = '[' + id + '] ' + role + ' "' + cut(name, 80) + '"';
      if (!name) {
        const h = hintOf(el);
        if (h) line += ' (' + h + ')';
      }
      const states = statesOf(el, role);
      if (states.length) line += ' ' + states.join(' ');
      if (role === 'link' && el.href) {
        const sameSite = el.origin === location.origin;
        line += ' -> ' + cut(sameSite ? el.pathname + el.search + el.hash : el.href, 100);
      }
      lines.push(line);
    }
    if (skipped) lines.push('… ' + skipped + ' more not shown; pass a query to narrow down');
    lines.push(...notes);
    // A dialog header first only when the page itself has nothing listed.
    if (lines[0] === '— page —') lines.shift();
    let text = lines.length ? lines.join('\n') : (args.only_new ? 'Nothing new since the last browser_find' : q ? 'No matching elements' : 'No links, buttons or fields on this page');
    return { text, next: R.next };
  },

  // Clicking happens in two steps. `aim` checks the element, scrolls it into
  // view and returns where it is; gx then clicks there with real (trusted)
  // mouse events, and `verify` checks the element got them, falling back to
  // script events if it didn't. `click` is the script-only path.
  aim(args) {
    const el = actionable(args.ref, args.force);
    const p = centre(el);
    arm(el);
    return { x: p.top.x, y: p.top.y, offscreen: p.offscreen, desc: describe(el) };
  },

  // Whether the whole click has arrived and been handled. Only looks, so
  // it's safe to ask while the click may still be on its way; `verify`
  // would click again.
  landed() {
    return !R.probe || R.probe.clicked;
  },

  verify() {
    const p = R.probe;
    R.probe = null;
    // No probe: the page changed (a navigation), so the click went through.
    if (!p || p.hit || !p.el.isConnected) return 'ok';
    const c = centre(p.el).local;
    scriptClick(p.el, c.x, c.y);
    return 'fallback';
  },

  click(args) {
    const el = actionable(args.ref, args.force);
    const c = centre(el).local;
    scriptClick(el, c.x, c.y);
    return 'Clicked ' + describe(el);
  },

  // Typing: `focus` readies the field (a <select> is picked right here), gx
  // types with real key events, and `typed` checks that the text arrived.
  focus(args) {
    const el = resolve(args.ref);
    if (disabled(el)) throw describe(el) + ' is disabled';
    if (el.readOnly && !args.keep) throw describe(el) + ' is readonly';
    const text = String(args.text ?? '');
    if (el.localName === 'select') {
      const want = text.toLowerCase();
      const opts = [...el.options];
      const o = opts.find((o) => clean(o.text).toLowerCase() === want || o.value.toLowerCase() === want)
        || opts.find((o) => clean(o.text).toLowerCase().includes(want));
      if (!o) throw 'no option "' + text + '"; options are: ' + opts.map((o) => '"' + clean(o.text) + '"').join(', ');
      el.focus();
      o.selected = true;
      fire(el);
      return { done: 'Picked "' + clean(o.text) + '" in ' + describe(el) };
    }
    if (el.localName === 'input' && ['checkbox', 'radio'].includes((el.type || '').toLowerCase())) {
      throw describe(el) + ' is a ' + el.type + '; use browser_click to toggle it';
    }
    const t = (el.type || '').toLowerCase();
    const textual = el.isContentEditable || el.localName === 'textarea'
      || (el.localName === 'input' && !['button', 'submit', 'reset', 'image', 'file', 'range', 'color', 'hidden'].includes(t));
    if (!textual && !args.keep) throw describe(el) + " doesn't take text" + (t === 'file' ? '; file uploads aren\'t supported yet' : '; type into a text field or editor');
    el.scrollIntoView({ block: 'center' });
    el.focus();
    if (args.keep) {
      // browser_press: focus only, leave what's there alone.
    } else if (el.isContentEditable) {
      // Select what's there so the typed text replaces it.
      const doc = el.ownerDocument;
      const range = doc.createRange();
      range.selectNodeContents(el);
      doc.getSelection().removeAllRanges();
      doc.getSelection().addRange(range);
    } else if ('value' in el && el.value) {
      // Select what's there so the typed text replaces it; fields without a
      // selection (email, number) are cleared instead.
      let selected = false;
      try {
        el.select();
        selected = el.selectionStart === 0 && el.selectionEnd === el.value.length;
      } catch (_) {}
      if (!selected) setValue(el, '');
    }
    const doc = el.ownerDocument;
    let focused = doc.activeElement;
    while (focused && focused.shadowRoot && focused.shadowRoot.activeElement) focused = focused.shadowRoot.activeElement;
    if (focused !== el) throw describe(el) + ' could not be focused';
    return { desc: describe(el) };
  },

  typed(args) {
    const el = resolve(args.ref);
    const want = String(args.text ?? '');
    const got = el.isContentEditable ? el.innerText.replace(/\n$/, '') : String(el.value ?? '');
    if (got === want) return 'ok';
    if (want && !got.trim()) {
      // Nothing arrived: put the text in from script instead.
      if (el.isContentEditable) {
        const doc = el.ownerDocument;
        const range = doc.createRange();
        range.selectNodeContents(el);
        doc.getSelection().removeAllRanges();
        doc.getSelection().addRange(range);
        if (!doc.execCommand('insertText', false, want)) { el.textContent = want; fire(el); }
      } else {
        setValue(el, want);
      }
      return 'fallback';
    }
    // Input masks, max lengths and autocompletes can change what was typed.
    return 'The field now shows "' + cut(el.type === 'password' ? '•••' : got, 200) + '"';
  },

  /** Script-only Enter, for when real key events can't be sent. */
  enter(args) {
    const el = resolve(args.ref);
    const opts = { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true, composed: true };
    const go = el.dispatchEvent(new KeyboardEvent('keydown', opts));
    el.dispatchEvent(new KeyboardEvent('keypress', opts));
    el.dispatchEvent(new KeyboardEvent('keyup', opts));
    if (go && el.form) el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit();
    return 'ok';
  },

  /** Script-only typing, for when real key events can't be sent. */
  type(args) {
    const r = tools.focus(args);
    if (r.done) return r.done;
    const el = resolve(args.ref);
    if (el.isContentEditable) {
      if (!el.ownerDocument.execCommand('insertText', false, String(args.text ?? ''))) { el.textContent = args.text; fire(el); }
    } else {
      setValue(el, String(args.text ?? ''));
    }
    return 'Typed into ' + describe(el);
  },

  eval(args) {
    const r = (0, eval)(args.expression);
    if (r === undefined) return 'undefined';
    return typeof r === 'string' ? r : JSON.stringify(r, null, 2);
  },
};

function run(tool, args) {
  try {
    return tools[tool](args);
  } catch (e) {
    return 'Error: ' + (e && e.message ? e.message : e);
  }
}
