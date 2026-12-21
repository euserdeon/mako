import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig, type Plugin } from 'vite';
import { en, type Strings } from './src/i18n/en.ts';

const PAGE = fileURLToPath(new URL('./src/page.html', import.meta.url));

/** Fills `src/page.html` with the site's strings, so the page is plain static HTML. */
function page(): Plugin {
  const escape = (text: string) =>
    text.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
  return {
    name: 'mako-page',
    transformIndexHtml: {
      order: 'pre',
      handler(html) {
        const source = html.replace('<!--page-->', () => readFileSync(PAGE, 'utf8'));
        return source.replace(/\{\{(\w+)\}\}/g, (_, key) => {
          const text = en[key as keyof Strings];
          if (text === undefined) throw new Error(`page.html uses an unknown string: ${key}`);
          return escape(text);
        });
      },
    },
    handleHotUpdate({ file, server }) {
      if (file.endsWith('page.html')) server.ws.send({ type: 'full-reload' });
    },
  };
}

export default defineConfig({ plugins: [page()], build: { target: 'es2022' } });
