// Playback progress reports shared by all web-based clients (web, desktop, TV).

import type { Session } from '@kinovna/core';
import type { PlaybackPlan, PlayerAdapter, PlayerState } from './types';

/** Report interval while playing (server spec 5.16). */
const INTERVAL_MS = 10_000;
/** A jump of the position by more than this (against the expected one) is a seek. */
const SEEK_THRESHOLD_MS = 3_000;
/** Repeated seeks (e.g. holding an arrow key) are reported once they settle. */
const SEEK_SETTLE_MS = 700;

type ProgressEvent = 'start' | 'progress' | 'pause' | 'seek' | 'stop';

/**
 * Sends the playback position to the server every 10 s, on pause, right after a seek and when
 * playback ends, together with the current audio and subtitle languages (remembered per series).
 * Seeks are recognised from position jumps, so every way of seeking (slider, keys, chapters) is
 * covered; integrations (scrobbling) get the new position immediately.
 */
export class WatchReporter {
	#session: Session;
	#itemId: string;
	#plan: PlaybackPlan;
	#adapter: PlayerAdapter;
	#position = 0;
	#duration = 0;
	#lastSent = 0;
	#started = false;
	#stopped = false;
	#playing = false;
	/** When the last position arrived (for the expected position while playing). */
	#timeAt = 0;
	#seekTimer: ReturnType<typeof setTimeout> | undefined;

	constructor(session: Session, itemId: string, plan: PlaybackPlan, adapter: PlayerAdapter) {
		this.#session = session;
		this.#itemId = itemId;
		this.#plan = plan;
		this.#adapter = adapter;
		this.#position = plan.resume_ms;
	}

	time(positionMs: number, durationMs: number) {
		const now = Date.now();
		const expected = this.#position + (this.#playing && this.#timeAt ? now - this.#timeAt : 0);
		const jumped = this.#timeAt > 0 && Math.abs(positionMs - expected) > SEEK_THRESHOLD_MS;
		this.#position = positionMs;
		this.#timeAt = now;
		if (durationMs > 0) this.#duration = durationMs;
		if (!this.#started || this.#stopped) return;
		if (jumped) {
			clearTimeout(this.#seekTimer);
			this.#seekTimer = setTimeout(() => !this.#stopped && this.#send('seek'), SEEK_SETTLE_MS);
		} else if (now - this.#lastSent >= INTERVAL_MS && this.#seekTimer === undefined) {
			this.#send('progress');
		}
	}

	state(state: PlayerState) {
		this.#playing = state === 'playing';
		this.#timeAt = Date.now();
		if (state === 'playing' && !this.#started) {
			this.#started = true;
			this.#send('start');
		} else if (state === 'paused' && this.#started) {
			this.#send('pause');
		}
	}

	/** End of playback (finished, navigation away, new plan). */
	stop(finished = false) {
		if (this.#stopped || !this.#started) return;
		this.#stopped = true;
		clearTimeout(this.#seekTimer);
		if (finished && this.#duration > 0) this.#position = this.#duration;
		this.#send('stop', true);
	}

	#send(event: ProgressEvent, keepalive = false) {
		this.#lastSent = Date.now();
		clearTimeout(this.#seekTimer);
		this.#seekTimer = undefined;
		const tracks = this.#adapter.tracks();
		const body = {
			media_item_id: this.#itemId,
			media_file_id: this.#plan.media_file_id,
			position_ms: Math.max(0, Math.round(this.#position)),
			duration_ms: this.#duration > 0 ? Math.round(this.#duration) : (this.#plan.duration_ms ?? null),
			audio_language: tracks.audioLanguage,
			subtitle_language: tracks.subtitleLanguage,
			session_id: this.#plan.session_id ?? null,
			event
		};
		// keepalive: the stop report survives closing the page
		this.#session.client.PUT('/api/v1/playback/progress', { body, keepalive }).catch(() => {});
	}
}
