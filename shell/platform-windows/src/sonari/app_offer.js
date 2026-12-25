// What a page has in its head for who makes an app of it: names, icons and its colour. Read once,
// when it is asked for.
(() => {
  const said = (name) => document.querySelector(`meta[name="${name}" i],meta[property="${name}" i]`)?.content?.trim() || '';
  const icons = [];
  for (const link of document.querySelectorAll('link[rel][href]')) {
    const rel = link.rel.toLowerCase().split(/\s+/);
    const touch = rel.some((r) => r.startsWith('apple-touch-icon'));
    if ((touch || rel.includes('icon')) && icons.length < 40) {
      icons.push({ url: link.href, sizes: link.getAttribute('sizes') || '', touch });
    }
  }
  return {
    name: said('apple-mobile-web-app-title') || said('application-name') || said('og:site_name'),
    color: said('theme-color'),
    title: document.title || '',
    icons,
  };
})()
