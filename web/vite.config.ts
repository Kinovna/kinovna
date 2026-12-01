import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';

// Kinovna server during development (`cargo run` in server/).
const server = process.env.KINOVNA_SERVER ?? 'http://127.0.0.1:8096';

// `vite build --mode desktop`: the copy bundled with the desktop app (clients/desktop). Tauri
// serves `index.html` for unknown paths, the Kinovna server serves `200.html`.
export default defineConfig(({ mode }) => ({
	plugins: [
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) => (filename.split(/[/\\]/).includes('node_modules') ? undefined : true)
			},
			// SPA: the server serves the build and falls back to 200.html for client-side routes.
			adapter:
				mode === 'desktop'
					? adapter({ pages: 'build-desktop', assets: 'build-desktop', fallback: 'index.html' })
					: adapter({ fallback: '200.html' })
		})
	],
	build: {
		// Tailwind v4 targets Safari 16.4+; older WebKit (macOS 12, iOS 15, desktop on older
		// Macs) would not know `@media (width >= ...)` or `color-mix()` and would show only the mobile layout.
		// Lightning CSS converts the resulting CSS for them too.
		cssMinify: 'lightningcss',
		cssTarget: ['safari15', 'chrome90', 'firefox90']
	},
	server: {
		proxy: {
			'/api': server,
			'/health': server,
			'/ready': server
		}
	}
}));
