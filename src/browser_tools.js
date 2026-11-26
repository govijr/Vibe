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
  return role + ' "' + cut(nameOf(el), 60) + '"';
}

/** The element behind a ref; if it was re-rendered, the one control with the same role and name. */
function resolve(raw) {
  const ref = Number(String(raw).replace(/^\D+/, ''));
  if (!ref) throw 'give the ref number from browser_find';
  if (ref < R.first) throw 'ref ' + ref + ' is from an earlier page. Call browser_find again.';
  const e = R.byId.get(ref);
  if (!e) throw 'no element with ref ' + ref + '. Call browser_find again.';
  const el = e.ref.deref();
  if (el && el.isConnected) return el;
  const same = collect().found.filter((c) => c.role === e.role && nameOf(c.el) === e.name);
  if (same.length === 1) {
    R.ids.set(same[0].el, ref);
    e.ref = new WeakRef(same[0].el);
    return same[0].el;
  }
  throw 'ref ' + ref + ' (' + e.role + ' "' + cut(e.name, 40) + '") is no longer on the page. Call browser_find again.';
}

/** Is `n` inside `el`, looking through shadow roots? */
function within(n, el) {
  for (; n; n = n.parentNode || n.host) if (n === el) return true;
  return false;
}

const tools = {
  read(args) {
    const max = args.max_chars || 20000;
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

  click(args) {
    const el = resolve(args.ref);
    if (disabled(el)) throw describe(el) + ' is disabled';
    el.scrollIntoView({ block: 'center', inline: 'center' });
    const r = el.getBoundingClientRect();
    const x = r.left + Math.min(r.width / 2, 20), y = r.top + r.height / 2;
    const root = el.getRootNode();
    const hit = (root.elementFromPoint ? root : el.ownerDocument).elementFromPoint(x, y);
    const ok = !hit || within(hit, el) || within(el, hit) || (el.labels && [...el.labels].some((l) => within(hit, l)));
    if (!ok && !args.force) {
      throw describe(el) + ' is covered by ' + describe(hit) + '. Close or dismiss that first, or pass force: true.';
    }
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
    return 'Clicked ' + describe(el);
  },

  type(args) {
    const el = resolve(args.ref);
    if (disabled(el)) throw describe(el) + ' is disabled';
    const text = String(args.text ?? '');
    el.scrollIntoView({ block: 'center' });
    el.focus();
    const fire = () => {
      el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
      el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
    };
    if (el.localName === 'select') {
      const want = text.toLowerCase();
      const opts = [...el.options];
      const o = opts.find((o) => clean(o.text).toLowerCase() === want || o.value.toLowerCase() === want)
        || opts.find((o) => clean(o.text).toLowerCase().includes(want));
      if (!o) throw 'no option "' + text + '"; options are: ' + opts.map((o) => '"' + clean(o.text) + '"').join(', ');
      o.selected = true;
      fire();
      return 'Picked "' + clean(o.text) + '" in ' + describe(el);
    }
    if (el.localName === 'input' && ['checkbox', 'radio'].includes((el.type || '').toLowerCase())) {
      throw describe(el) + ' is a ' + el.type + '; use browser_click to toggle it';
    }
    if (el.isContentEditable) {
      // Rich editors only notice text that arrives through editing commands.
      const sel = el.ownerDocument.getSelection();
      const range = el.ownerDocument.createRange();
      range.selectNodeContents(el);
      sel.removeAllRanges();
      sel.addRange(range);
      if (!el.ownerDocument.execCommand('insertText', false, text)) {
        el.textContent = text;
        fire();
      }
    } else {
      // Go through the native setter so frameworks like React see the change.
      const win = el.ownerDocument.defaultView;
      const proto = el.localName === 'textarea' ? win.HTMLTextAreaElement.prototype : win.HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(el, text); else el.value = text;
      fire();
    }
    if (args.submit) {
      const opts = { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true, composed: true };
      const go = el.dispatchEvent(new KeyboardEvent('keydown', opts));
      el.dispatchEvent(new KeyboardEvent('keypress', opts));
      el.dispatchEvent(new KeyboardEvent('keyup', opts));
      if (go && el.form) el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit();
    }
    return 'Typed into ' + describe(el) + (args.submit ? ' and submitted' : '');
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
