# Website and docs

The public website for b4ai: home page, docs, pricing, changelog, security and legal pages. Built with
[Astro](https://astro.build) and [Starlight](https://starlight.astro.build) (for the docs).

```sh
cd site
npm install
npm run dev        # main site: http://localhost:4321, reloads on save
npm run dev:docs   # docs: http://localhost:4322 (run both to follow links between them)
npm run build      # main site in dist/, docs in dist-docs/
```

The main site (b4ai.xyz) and the docs (docs.b4ai.xyz) are two builds from this one folder: `astro.config.mjs` and
`astro.docs.config.mjs`. Links between them come from `main()` and `docs()` in `src/site.ts`.

If a build ever links to a stylesheet that doesn't exist, delete `dist/`, `dist-docs/` and `.astro/` and build again.

## Where things are

| Path | What |
|---|---|
| `src/pages/index.astro` | Home page |
| `src/scripts/globe.ts` | The hero globe: an ASCII Earth on a character grid (shaded land, Braille oceans, glowing rim, inner core) that bursts into 150 shards on scroll; still for reduced motion |
| `src/scripts/land.ts` | The land map the globe uses (240 x 120, from Natural Earth, public domain) |
| `src/components/Backdrop.astro`, `src/scripts/backdrop.ts` | The living background on every page: twinkling dust in drifting clouds, parallax on scroll, lights up near the pointer; vignette and paper grain |
| `src/pages/pricing.astro`, `security.astro` | Pricing and security pages |
| `src/pages/changelog.md` | Changelog (Markdown) |
| `src/pages/terms.md`, `privacy.md`, `acceptable-use.md` | Legal drafts. Each shows a DRAFT banner until `draft: false` is set in its front matter |
| `docs-src/content/docs/` | Docs pages (Markdown), served at docs.b4ai.xyz. The sidebar order is in `astro.docs.config.mjs` |
| `public/_redirects` | Sends old `b4ai.xyz/docs/...` links to docs.b4ai.xyz |
| `wrangler.jsonc`, `wrangler.docs.jsonc` | Cloudflare settings for the two deploys |
| `src/components/Box.astro` | Box with an ASCII border (`+ - |`) that resizes with its content |
| `src/components/ThemeToggle.astro`, `ThemeProvider.astro` | Cream (default) / terminal theme, shared by site and docs |
| `src/styles/tokens.css` | Colours and font. `starlight.css` maps them onto the docs theme |
| `src/site.ts` | Product name, links and contact emails |
| `public/fonts/` | Departure Mono (SIL Open Font License, licence file alongside) |

## Before launch

- **Company details:** search for `TODO(company)` and fill in the `[bracketed]` placeholders in the legal pages.
- **Legal:** a lawyer reviews the three legal pages (especially the crypto section of the terms). Then set `draft: false`.
- **Hosting:** Cloudflare Workers that only serve static files: `b4ai` (dist/ at b4ai.xyz, config `wrangler.jsonc`)
  and `b4ai-docs` (dist-docs/ at docs.b4ai.xyz, config `wrangler.docs.jsonc`), plus `b4ai-www`, which redirects
  www.b4ai.xyz to b4ai.xyz (`wrangler.www.jsonc`, `www-redirect.js`; it rarely needs redeploying: `npm run deploy:www`).
  Deploy the site and docs with `npm run deploy` after `npx wrangler login`. Keep Cloudflare Web Analytics and Bot Fight Mode off: the privacy policy
  promises no cookies and no analytics.
- **Security email:** must exist before the security page goes live.
