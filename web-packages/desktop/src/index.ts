// Bridge to the Kinovna desktop app (Tauri commands in clients/desktop/src-tauri/src/server.rs).
// Only call these when `isDesktop()` is true.

import { t } from '@kinovna/core';
import { Channel, invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

export interface ServerInfo {
	/** Normalized address with a trailing slash. */
	url: string;
	name: string;
}

/** Error from the desktop app; `code` is translated as `desktop.error.<code>`. */
export interface DesktopError {
	code: 'invalid_url' | 'unreachable' | 'not_kinovna' | 'load_failed' | 'internal';
	message: string;
}

function isDesktopError(e: unknown): e is DesktopError {
	return typeof e === 'object' && e !== null && 'code' in e && 'message' in e;
}

/** Readable message for a failed desktop command. */
export function desktopErrorMessage(e: unknown): string {
	if (isDesktopError(e)) return e.code === 'internal' ? e.message : t(`desktop.error.${e.code}`);
	return e instanceof Error ? e.message : String(e);
}

/** Saved server address (`null` on the first start). */
export function savedServer(): Promise<string | null> {
	return invoke<string | null>('server_get');
}

/** Checks that a Kinovna server answers at the address. */
export function checkServer(url: string): Promise<ServerInfo> {
	return invoke<ServerInfo>('server_check', { url });
}

/** Saves the address and loads the server's UI into the window. */
export function connectServer(url: string): Promise<void> {
	return invoke('server_connect', { url });
}

/** Goes back to the server choice in the bundled UI. */
export function changeServer(): Promise<void> {
	return invoke('server_change');
}

/** Address for display (without the trailing slash). */
export function displayServer(url: string): string {
	return url.replace(/\/+$/, '');
}

export interface UpdateProgress {
	downloaded: number;
	/** Missing when the size is unknown. */
	total?: number | null;
}

/**
 * Downloads and installs the newest app version, then the app restarts (only when
 * `canSelfUpdate()`). Resolves only on failure paths; throws `{ code, message }` with `code`
 * translated as `appUpdate.error.<code>`.
 */
export function installUpdate(onProgress: (progress: UpdateProgress) => void): Promise<void> {
	const progress = new Channel<UpdateProgress>();
	progress.onmessage = onProgress;
	return invoke('update_install', { progress });
}

/** Readable message for a failed update. */
export function updateErrorMessage(e: unknown): string {
	if (typeof e === 'object' && e !== null && 'code' in e && 'message' in e) {
		const { code, message } = e as { code: string; message: string };
		return code === 'failed' ? t('appUpdate.error.failed', { error: message }) : t(`appUpdate.error.${code}`);
	}
	return t('appUpdate.error.failed', { error: e instanceof Error ? e.message : String(e) });
}

/** Toggles full screen of the app window (the video plays inside it). */
export async function toggleFullscreen(): Promise<void> {
	const window = getCurrentWindow();
	await window.setFullscreen(!(await window.isFullscreen()));
}

/** Leaves full screen (Escape). */
export async function exitFullscreen(): Promise<void> {
	const window = getCurrentWindow();
	if (await window.isFullscreen()) await window.setFullscreen(false);
}
