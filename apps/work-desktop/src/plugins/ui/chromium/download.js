// Only invoked from the native context action. The agent cannot supply a URL.
(async function(origin, x, y, expected) {
  if (window !== top || location.origin !== origin || document.visibilityState !== 'visible') return null;
  const a = document.elementFromPoint(x, y)?.closest('a[href]');
  if (!a || !/^https?:$/.test(a.protocol) || a.origin !== origin || !a.href.startsWith(origin + "/") || a.href.length > 4096) return null;
  const href = a.href;
  if (expected === null) return href;
  if (href !== expected) return null;
  const limit = 4 * 1024 * 1024;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 4000);
  try {
    const response = await fetch(href, {mode:'same-origin', redirect:'error', signal:controller.signal});
    if (!response.ok || !response.body || Number(response.headers.get('content-length')) > limit) return null;
    const reader = response.body.getReader();
    let total = 0;
    const chunks = [];
    for (;;) {
      const {done, value} = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > limit) return null;
      for (let i = 0; i < value.length; i += 8192) {
        chunks.push(String.fromCharCode(...value.subarray(i, i + 8192)));
      }
    }
    return btoa(chunks.join(''));
  } finally {
    controller.abort();
    clearTimeout(timer);
  }
})
