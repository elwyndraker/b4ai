// The product's name and the details that go with it. Domain: b4ai.xyz.
// Search the repo for "TODO(company)" for what is still to fill in (legal pages).
export const site = {
	name: 'b4AI',
	tagline: 'Browser for AI',
	github: 'https://github.com/elwyndraker/b4ai',
	securityEmail: 'security@b4ai.xyz',
	contactEmail: 'hello@b4ai.xyz',
};

// The main site (b4ai.xyz) and the docs (docs.b4ai.xyz) are two separate builds, so links between them are
// absolute. In `npm run dev` / `npm run dev:docs` they point at the two local dev servers instead.
const dev = import.meta.env.DEV;
export const mainUrl = dev ? 'http://localhost:4321' : 'https://b4ai.xyz';
export const docsUrl = dev ? 'http://localhost:4322' : 'https://docs.b4ai.xyz';

/** A page on the main site, e.g. main('/pricing/'). */
export const main = (path = '/') => mainUrl + path;
/** A page in the docs, e.g. docs('/security-model/'). */
export const docs = (path = '/') => docsUrl + path;
