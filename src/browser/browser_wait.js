// browser_wait's check: whether the text, element and address it was given
// are all on the page or, with `gone`, all off it. browser.rs calls this as
//   (function (args) {...})({...})
// now and then, and gets {met} with how long the check `took` in
// milliseconds (so gx can space checks out on heavy pages), or {error}.
(function (args) {
  const t0 = performance.now();
  // The page, its open shadow roots and its same-site frames.
  const roots = [];
  const collect = (root) => {
    roots.push(root);
    for (const el of root.querySelectorAll('*')) {
      if (el.shadowRoot) collect(el.shadowRoot);
      else if (el.localName === 'iframe' || el.localName === 'frame') {
        let doc = null;
        try { doc = el.contentDocument; } catch (_) {}
        if (doc) collect(doc);
      }
    }
  };
  const all = () => { if (!roots.length) collect(document); return roots; };
  const visible = (el) => el.getClientRects().length > 0
    && el.ownerDocument.defaultView.getComputedStyle(el).visibility !== 'hidden';
  const clean = (s) => (s || '').replace(/\s+/g, ' ').toLowerCase();

  const checks = [];
  if (args.url) checks.push(() => location.href.includes(args.url));
  if (args.selector) {
    try { document.querySelector(args.selector); } catch (_) { return { error: 'selector isn\'t valid CSS' }; }
    checks.push(() => all().some((r) => [...r.querySelectorAll(args.selector)].some(visible)));
  }
  if (args.text) {
    const want = clean(args.text).trim();
    const has = (el) => !!el && clean(el.innerText).includes(want);
    // The page itself first: it's the usual place, and the quickest to check.
    checks.push(() => has(document.body)
      || all().some((r) => r !== document && (r.body ? has(r.body) : [...r.children].some((el) => visible(el) && has(el)))));
  }
  // A page that's still arriving has nothing on it yet, which isn't "gone".
  const met = args.gone
    ? document.readyState !== 'loading' && !!document.body && checks.every((c) => !c())
    : checks.every((c) => c());
  return { met, took: performance.now() - t0 };
})
