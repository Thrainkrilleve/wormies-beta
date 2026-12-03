import { sentrySvelteKit } from '@sentry/sveltekit/vite';
import adapter from '@sveltejs/adapter-node';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vitest/config';

// In dev the Axum API runs separately; proxy the backend paths so the whole app
// (including the EVE SSO flow, Discord linking and both WebSockets) lives on the vite
// origin.
const backend = 'http://127.0.0.1:3000';

// Every build ships its source maps; the code is public anyway. With SENTRY_AUTH_TOKEN set
// (the published images), the bundles also get debug IDs and the maps go up to the error
// tracker, so reports point at the source. Nothing else of the Sentry plugin runs.
const sentry = process.env.SENTRY_AUTH_TOKEN
	? sentrySvelteKit({
			sentryUrl: process.env.SENTRY_URL,
			org: process.env.SENTRY_ORG,
			project: process.env.SENTRY_PROJECT,
			authToken: process.env.SENTRY_AUTH_TOKEN,
			release: { name: process.env.PUBLIC_SENTRY_RELEASE || undefined },
			sourcemaps: { filesToDeleteAfterUpload: [] },
			autoInstrument: false,
			buildTimeInstrumentation: false,
			telemetry: false,
		})
	: [];

export default defineConfig({
	build: { sourcemap: true },
	plugins: [
		sentry,
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true,
			},
			adapter: adapter(),
			// Every build gets its own version (the build time), served at
			// `/_app/version.json`. A page open across a deploy polls it, and asks again
			// whenever a socket comes back; `UpdateWatcher` reloads on a new one, and a route
			// whose code is gone loads from the server instead of failing.
			version: { pollInterval: 5 * 60_000 },
			// Sent as a header on every rendered page. Nothing is prerendered, so `auto`
			// always picks a fresh nonce, which SvelteKit puts on its own scripts and
			// app.html puts on the theme script.
			csp: {
				mode: 'auto',
				directives: {
					'default-src': ['self'],
					'script-src': ['self'],
					// The markup carries `style="..."` attributes (Svelte's `style:`, server
					// rendered, and positions from bits-ui), which a nonce cannot cover.
					'style-src': ['self', 'unsafe-inline'],
					// Portraits, logos and type icons come from EVE's image server; `data:`
					// and `blob:` are images made in the page.
					'img-src': ['self', 'data:', 'blob:', 'https://images.evetech.net'],
					// `self` covers ws: and wss: on the same host, which is where both
					// sockets connect.
					'connect-src': ['self'],
					'object-src': ['none'],
					'base-uri': ['self'],
					'frame-ancestors': ['none'],
					// Every form here is handled in script. Signing in goes to EVE and
					// Discord by redirect, which form-action does not restrict.
					'form-action': ['self'],
				},
			},
		}),
	],
	server: {
		proxy: {
			'/api': backend,
			'/auth': backend,
			'/discord': backend,
			'/ws': { target: backend, ws: true },
		},
	},
	test: {
		// Unit tests cover pure logic only. `e2e/` is Playwright's and must stay out of
		// vitest's reach, or it collects those specs and fails on the wrong runner.
		include: ['src/**/*.test.ts'],
	},
});
