import { isDesktop } from '@kinovna/core';
import { desktopProfile, syncCapabilities, webProfile } from '@kinovna/player';
import { session } from './session.ts';

let pending: Promise<void> | null = null;

/**
 * Registers this client's capability profile for the signed-in device (once per page load):
 * mpv in the desktop app, the browser's player otherwise. Failures are retried on the next call;
 * playback then falls back to the server's default profile for the platform.
 */
export function ensureCapabilities(): Promise<void> {
	pending ??= syncCapabilities(session, isDesktop() ? desktopProfile() : webProfile()).catch(() => {
		pending = null;
	});
	return pending;
}
