// Presentation only: the website still owns the feed, login and playback.
(() => {
  if (window.top !== window) return;
  const host = location.hostname.toLowerCase();
  const fixture = (host === 'localhost' || location.protocol === 'file:') && window.__vibeReelsFixture === true;
  const instagram = fixture || host === 'instagram.com' || host.endsWith('.instagram.com');
  const tiktok = host === 'tiktok.com' || host.endsWith('.tiktok.com');
  if (!instagram && !tiktok) return;
  if (window.__vibeReelsCleanup) window.__vibeReelsCleanup();

  const css = `
    html.vibe-reels-feed, html.vibe-reels-feed body {
      background: var(--vibe-reels-bg) !important;
      color: var(--vibe-reels-text) !important;
      color-scheme: var(--vibe-reels-scheme);
      --ig-primary-background: var(--vibe-reels-bg);
      --ig-secondary-background: var(--vibe-reels-bg);
      --ig-primary-text: var(--vibe-reels-text);
    }
    html.vibe-reels-feed .vibe-reels-navigation,
    html.vibe-reels-feed [data-e2e="browse-sidebar"],
    html.vibe-reels-feed [data-e2e="suggest-accounts"],
    html.vibe-reels-feed [data-e2e="follow-accounts"] { display: none !important; }
    html.vibe-reels-feed .vibe-reel-item {
      box-sizing: border-box !important;
      height: 100vh !important; height: 100dvh !important;
      min-height: 100vh !important; min-height: 100dvh !important;
      max-height: 100vh !important; max-height: 100dvh !important;
      display: flex !important;
      align-items: center !important;
      justify-content: center !important;
      flex-shrink: 0 !important;
      scroll-snap-align: start !important;
      scroll-snap-stop: always;
    }
    html.vibe-reels-feed .vibe-reel-scroll { scroll-snap-type: y mandatory !important; scroll-padding: 0 !important; }
    /* Leave room for Instagram's action rail. Narrow panels may need a
       shorter video to preserve its aspect ratio without covering the rail. */
    html.vibe-reels-feed .vibe-reel-media {
      width: min(calc(100vw - 80px), calc((100vh - 16px) * var(--vibe-reel-ratio, 0.5625))) !important;
      height: min(calc(100vh - 16px), calc((100vw - 80px) * var(--vibe-reel-inverse-ratio, 1.7778))) !important;
      max-width: none !important;
      max-height: none !important;
      flex: 0 0 auto !important;
    }
    html.vibe-reels-feed .vibe-reel-media > video {
      width: 100% !important;
      height: 100% !important;
      object-fit: contain !important;
    }
  `;

  function feedIsVisible() {
    const path = location.pathname.toLowerCase();
    const login = /\/(accounts\/login|login|signup|challenge|checkpoint|oauth|auth)(\/|$)/.test(path);
    return !login && (fixture || tiktok || (instagram && /^\/reels(?:\/|$)/.test(path)));
  }
  function findNavigation() {
    // Instagram's narrow layout may render the bottom bar without a nav tag.
    // Find a compact row containing several distinct site navigation links.
    document.querySelectorAll('a[href], [role="navigation"], nav').forEach(node => {
      if (!node.matches('a[href]')) return;
      let box = node.parentElement;
      for (let n = 0; box && n < 7 && box !== document.body; n++, box = box.parentElement) {
        const links = [...box.querySelectorAll('a[href]')];
        const targets = new Set(links.map(a => {
          try { return new URL(a.href, location.href).pathname.split('/').filter(Boolean)[0] || 'home'; }
          catch (_) { return ''; }
        }).filter(Boolean));
        const rect = box.getBoundingClientRect();
        if (targets.size >= 4 && rect.width >= innerWidth * 0.65 && rect.height > 20 && rect.height < 120 && (rect.bottom > innerHeight - 140 || getComputedStyle(box).position === 'fixed')) {
          box.classList.add('vibe-reels-navigation');
          break;
        }
      }
    });
    document.querySelectorAll('nav[aria-label="Main navigation"], nav[aria-label="Primary"]').forEach(el => el.classList.add('vibe-reels-navigation'));
  }
  function findCards() {
    document.querySelectorAll('video').forEach(video => {
      if (instagram) {
        const videoRect = video.getBoundingClientRect();
        if (videoRect.width > 0 && videoRect.height > 0) {
          // Find the largest wrapper that still closely matches the video,
          // stopping before the adjacent buttons and their shared container.
          let media = video.parentElement;
          let candidate = null;
          for (let depth = 0; media && depth < 10; depth++, media = media.parentElement) {
            const rect = media.getBoundingClientRect();
            if (rect.width > videoRect.width * 1.15 || rect.height > videoRect.height * 1.15 || media.querySelectorAll('video').length !== 1) break;
            if (rect.width >= videoRect.width * .9 && rect.height >= videoRect.height * .9) candidate = media;
          }
          if (candidate) {
            const ratio = video.videoWidth && video.videoHeight ? video.videoWidth / video.videoHeight : videoRect.width / videoRect.height;
            const boundedRatio = Math.max(.35, Math.min(ratio, 1));
            candidate.style.setProperty('--vibe-reel-ratio', String(boundedRatio));
            candidate.style.setProperty('--vibe-reel-inverse-ratio', String(1 / boundedRatio));
            candidate.classList.add('vibe-reel-media');
          }
        }
      }
      let node = video.parentElement;
      for (let depth = 0; node && node.parentElement && node.parentElement !== document.body && depth < 14; depth++, node = node.parentElement) {
        const siblings = [...node.parentElement.children];
        const rect = node.getBoundingClientRect();
        // Pick the feed's repeated card wrapper, not a video wrapper nested
        // inside it. Cards may contain posters rather than loaded videos.
        const peers = siblings.filter(el => {
          const r = el.getBoundingClientRect();
          return r.width > innerWidth * .3 && r.height > innerHeight * .25 && (el.querySelector('video, img') || el === node);
        });
        if (peers.length >= 2 && peers.includes(node) && rect.width > innerWidth * .3) {
          peers.forEach(el => el.classList.add('vibe-reel-item'));
          let scroll = node.parentElement;
          while (scroll && scroll !== document.documentElement) {
            if (scroll.scrollHeight > scroll.clientHeight + 5 && /(auto|scroll)/.test(getComputedStyle(scroll).overflowY)) break;
            scroll = scroll.parentElement;
          }
          (scroll || document.documentElement).classList.add('vibe-reel-scroll');
          break;
        }
      }
    });
  }
  let queued = false;
  function update() {
    queued = false;
    const root = document.documentElement;
    if (!root) return;
    const feed = feedIsVisible();
    root.classList.toggle('vibe-reels-feed', feed);
    let style = document.getElementById('vibe-reels-style');
    if (!style) { style = document.createElement('style'); style.id = 'vibe-reels-style'; (document.head || root).appendChild(style); }
    if (style.textContent !== css) style.textContent = css;
    const theme = window.__vibeReelsTheme || { background: '#151515', text: '#f5f5f5', dark: true };
    root.style.setProperty('--vibe-reels-bg', theme.background);
    root.style.setProperty('--vibe-reels-text', theme.text);
    root.style.setProperty('--vibe-reels-scheme', theme.dark ? 'dark' : 'light');
    if (feed) { findNavigation(); findCards(); }
  }
  function schedule() { if (!queued) { queued = true; requestAnimationFrame(update); } }
  let observer;
  function start() { schedule(); observer = new MutationObserver(schedule); observer.observe(document.documentElement, {childList: true, subtree: true}); }
  if (document.documentElement) start(); else document.addEventListener('DOMContentLoaded', start, {once: true});
  addEventListener('popstate', schedule);
  addEventListener('resize', schedule);
  addEventListener('vibe-reels-theme', schedule);
  window.__vibeReelsCleanup = () => {
    if (observer) observer.disconnect();
    removeEventListener('popstate', schedule); removeEventListener('resize', schedule); removeEventListener('vibe-reels-theme', schedule);
    document.documentElement.classList.remove('vibe-reels-feed', 'vibe-reel-scroll');
    document.querySelectorAll('.vibe-reels-navigation, .vibe-reel-item, .vibe-reel-scroll, .vibe-reel-media').forEach(el => {
      el.classList.remove('vibe-reels-navigation', 'vibe-reel-item', 'vibe-reel-scroll', 'vibe-reel-media');
      el.style.removeProperty('--vibe-reel-ratio');
      el.style.removeProperty('--vibe-reel-inverse-ratio');
    });
  };
})();
