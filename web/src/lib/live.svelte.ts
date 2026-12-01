import { invalidate } from '$app/navigation';
import type { ServerEvent } from '@kinovna/core';
import { session } from '#lib/session.ts';

/** Shortest gap between two reloads caused by events (bursts like job progress). */
const THROTTLE_MS = 750;

/**
 * Subscribes the calling component to live server events for its lifetime. `handler` runs for
 * the given kinds and for `resync` (after a reconnect everything may be stale).
 */
export function onServerEvents(kinds: string[], handler: (event: ServerEvent) => void) {
	$effect(() => session.events.on(kinds, handler));
}

/**
 * Reloads data (`invalidate(key)` or a callback) when matching events arrive, at most once per
 * `THROTTLE_MS`. `filter` limits events to the ones relevant for the page.
 */
export function liveReload(
	kinds: string[],
	reload: string | (() => unknown),
	filter: (event: ServerEvent) => boolean = () => true
) {
	let timer: ReturnType<typeof setTimeout> | null = null;
	let last = 0;
	const run = () => {
		timer = null;
		last = Date.now();
		void (typeof reload === 'string' ? invalidate(reload) : reload());
	};
	onServerEvents(kinds, (event) => {
		if (event.kind !== 'resync' && !filter(event)) return;
		if (timer) return;
		timer = setTimeout(run, Math.max(0, THROTTLE_MS - (Date.now() - last)));
	});
	$effect(() => () => {
		if (timer) clearTimeout(timer);
	});
}
