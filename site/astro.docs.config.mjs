// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

// The docs, served at docs.b4ai.xyz. Pages are Markdown in docs-src/content/docs/; the sidebar order is below.
// Components, styles, fonts and the favicon are shared with the main site (src/, public/).
// Build: npm run build:docs (output in dist-docs/). Dev: npm run dev:docs (http://localhost:4322).
export default defineConfig({
	devToolbar: { enabled: false },
	site: 'https://docs.b4ai.xyz',
	srcDir: './docs-src',
	outDir: './dist-docs',
	server: { port: 4322 },
	integrations: [
		starlight({
			title: 'b4AI docs',
			description: 'A headless browser built for AI agents.',
			favicon: '/favicon.svg',
			customCss: ['./src/styles/tokens.css', './src/styles/starlight.css'],
			components: {
				ThemeProvider: './src/components/ThemeProvider.astro',
				ThemeSelect: './src/components/ThemeToggle.astro',
				SocialIcons: './src/components/DocsNav.astro',
				SkipLink: './src/components/DocsSkipLink.astro',
			},
			expressiveCode: {
				themes: ['github-dark', 'github-light'],
				styleOverrides: {
					borderRadius: '0',
					borderColor: 'var(--line)',
					codeFontFamily: 'var(--font)',
					uiFontFamily: 'var(--font)',
					codeBackground: 'var(--panel)',
					frames: {
						shadowColor: 'transparent',
						editorBackground: 'var(--panel)',
						terminalBackground: 'var(--panel)',
						editorTabBarBackground: 'var(--panel)',
						editorActiveTabBackground: 'var(--panel)',
						terminalTitlebarBackground: 'var(--panel)',
						terminalTitlebarBorderBottomColor: 'var(--line)',
						terminalTitlebarDotsForeground: 'var(--faint)',
						terminalTitlebarDotsOpacity: '0.6',
					},
				},
			},
			sidebar: [
				{
					label: 'Start here',
					items: [
						{ label: 'Quickstart', link: '/' },
						{ label: 'Upgrade b4AI', slug: 'upgrade' },
						{ label: 'Concepts', slug: 'concepts' },
						{ label: 'Connect an AI app (MCP)', slug: 'mcp' },
					],
				},
				{
					label: 'Reference',
					items: [
						{ label: 'Commands', slug: 'commands' },
						{ label: 'Scripts and built-in agent', slug: 'automation' },
						{ label: 'Policy file', slug: 'policy' },
						{ label: 'Python SDK', slug: 'python' },
						{ label: 'TypeScript SDK', slug: 'typescript' },
					],
				},
				{
					label: 'Guides',
					items: [
						{ label: 'Security model', slug: 'security-model' },
						{ label: 'Wallets and payments', slug: 'wallet' },
						{ label: 'Testing your web app', slug: 'dev-mode' },
						{ label: 'Saved logins and identity', slug: 'identity' },
						{ label: 'Self-hosting', slug: 'self-hosting' },
					],
				},
				{ label: 'FAQ', slug: 'faq' },
			],
		}),
	],
});
