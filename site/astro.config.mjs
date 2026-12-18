// @ts-check
import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';

// The main site, served at b4ai.xyz. Pages are in src/pages. The docs are a separate build served at
// docs.b4ai.xyz: see astro.docs.config.mjs.
export default defineConfig({
	// The dev toolbar is Astro's own debugging pop-up in `npm run dev`; never part of the built site.
	devToolbar: { enabled: false },
	site: 'https://b4ai.xyz',
	integrations: [sitemap()],
});
