import { adminArea } from '#lib/admin-areas.ts';
import { ensureCapabilities } from '#lib/capabilities.ts';
import { session } from '#lib/session.ts';
import { ensureSubtitleStyle } from '#lib/subtitle-style.svelte.ts';
import { errorMessage, isDesktopShellPage, loadProfiles } from '@kinovna/core';
import { error, redirect } from '@sveltejs/kit';
import type { LayoutLoad } from './$types';

// SPA: everything renders in the browser, the server only serves static files and the API.
export const ssr = false;
export const prerender = false;

const PUBLIC = ['/login', '/setup', '/register'];
/** "Who's watching?" is asked once per app start (tab or desktop window); a reload does not ask again. */
const PROFILE_ASKED = 'kinovna.profileAsked';

/** Initializes the session once and guards every navigation. */
export const load: LayoutLoad = async ({ url }) => {
	const path = url.pathname;
	// desktop app before a server was chosen: only the server choice, there is no API here
	if (isDesktopShellPage()) {
		if (path !== '/connect') redirect(307, '/connect');
		return {};
	}
	if (path === '/connect') redirect(307, '/');
	try {
		await session.init();
	} catch (e) {
		error(503, errorMessage(e));
	}
	if (session.needsSetup) {
		if (path !== '/setup') redirect(307, '/setup');
	} else if (!session.user) {
		// after sign-in back to the original page (e.g. a link from a TV QR code)
		if (path !== '/login' && path !== '/register') redirect(307, path === '/' ? '/login' : `/login?next=${encodeURIComponent(path + url.search)}`);
	} else if (PUBLIC.includes(path) || (path.startsWith('/admin') && !session.canAny(adminArea(path)?.permissions ?? []))) {
		redirect(307, '/');
	} else {
		void ensureCapabilities();
		ensureSubtitleStyle();
		// app start of an account with more profiles: first "Who's watching?" (as after sign-in)
		if (!sessionStorage.getItem(PROFILE_ASKED)) {
			sessionStorage.setItem(PROFILE_ASKED, '1');
			const profiles = path === '/profiles' ? null : await loadProfiles(session.client).catch(() => null);
			if (profiles && profiles.profiles.length > 1) redirect(307, `/profiles?next=${encodeURIComponent(path + url.search)}`);
		}
	}
	return {};
};
