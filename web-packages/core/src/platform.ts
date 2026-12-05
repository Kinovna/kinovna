// Which client runs this UI: a browser or the Kinovna desktop app (Tauri + mpv).

import type { Schemas } from '@kinovna/api-client';

/** Injected by the desktop app into every page (`clients/desktop/src-tauri/src/lib.rs`). */
export interface DesktopShell {
	/** Origin of the bundled UI (the "connect to server" screen). */
	origin: string;
	/** Desktop app version. */
	version: string;
	/**
	 * Video inside the app window (Windows: mpv.exe, macOS: bundled libmpv). Missing in desktop
	 * apps before 0.1.13, where only Windows embedded the video.
	 */
	embed?: boolean;
	/**
	 * The app installs updates itself (`installUpdate` in @kinovna/desktop). Missing in desktop
	 * apps before 0.1.25 and in installs the app cannot replace (Flatpak, a copied binary).
	 */
	updater?: boolean;
	/** Installed from an app store (Microsoft Store): the store updates the app (desktop 0.1.29+). */
	store?: boolean;
}

declare global {
	// eslint-disable-next-line no-var
	var __KINOVNA_SHELL__: DesktopShell | undefined;
}

/** The desktop app, or `null` in a browser. */
export function desktopShell(): DesktopShell | null {
	return globalThis.__KINOVNA_SHELL__ ?? null;
}

/** Running inside the desktop app (playback goes to mpv). */
export function isDesktop(): boolean {
	return desktopShell() !== null;
}

/** The bundled desktop UI before a server was chosen (not a page served by the server). */
export function isDesktopShellPage(): boolean {
	const shell = desktopShell();
	return shell !== null && globalThis.location?.origin === shell.origin;
}

function operatingSystem(): 'windows' | 'macos' | 'linux' {
	const ua = globalThis.navigator?.userAgent ?? '';
	return /Windows/.test(ua) ? 'windows' : /Mac OS/.test(ua) ? 'macos' : 'linux';
}

/** Platform for device registration; picks the server's default capability profile. */
export function devicePlatform(): Schemas['Platform'] {
	return isDesktop() ? operatingSystem() : 'web';
}

/** Can the desktop app install an update itself (otherwise only a download link)? */
export function canSelfUpdate(): boolean {
	return desktopShell()?.updater === true;
}

/** The app is updated by an app store: no update banner or download links. */
export function storeManaged(): boolean {
	return desktopShell()?.store === true;
}

/** Version reported with the device (desktop app only). */
export function appVersion(): string | null {
	return desktopShell()?.version ?? null;
}
