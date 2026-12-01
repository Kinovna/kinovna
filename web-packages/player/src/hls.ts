// HLS adapter (server remux / audio transcode): native HLS in Safari, hls.js elsewhere.
//
// The server playlist starts at `plan.stream_offset_ms` and only grows while ffmpeg works, so the
// adapter reports absolute media time (offset + element time) and seeks outside the generated
// range by asking the server to restart from the new position.

import type Hls from 'hls.js';
import { SubtitleRenderer } from './subtitles';
import { holdPlanTracks } from './tracks';
import { createVideoElement } from './video';
import { Emitter, type AudioOption, type PlaybackPlan, type PlayerAdapter, type PlayerEvents, type SubtitleTrack } from './types';

/** How much hls.js loads ahead (direct play and Safari's native HLS decide on their own). */
export interface HlsBuffer {
	/** Seconds loaded ahead. */
	aheadSeconds: number;
	/** Upper bound of the forward buffer in MB (browsers also cap Media Source memory). */
	maxMb: number;
}

/** Computers and phones: two minutes ahead, the size Chrome's Media Source allows for video. */
export const DESKTOP_BUFFER: HlsBuffer = { aheadSeconds: 120, maxMb: 150 };
/** Smart TVs (LG webOS) have far less memory: shorter and smaller, or the TV ends the app. */
export const TV_BUFFER: HlsBuffer = { aheadSeconds: 60, maxMb: 80 };

export interface HlsOptions {
	poster?: string;
	buffer?: HlsBuffer;
}

const NATIVE_HLS = 'application/vnd.apple.mpegurl';

/** `/api/v1/hls/{id}/master.m3u8?sig` → `/api/v1/hls/{id}{suffix}?sig`. */
function sessionUrl(planUrl: string, suffix: string): string {
	const url = new URL(planUrl, location.href);
	url.pathname = url.pathname.replace(/\/master\.m3u8$/, suffix);
	return url.href;
}

export class HlsAdapter implements PlayerAdapter {
	readonly kind = 'hls' as const;
	#container: HTMLElement;
	#options: HlsOptions;
	#video: HTMLVideoElement | null = null;
	#hls: Hls | null = null;
	#plan: PlaybackPlan | null = null;
	#offsetMs = 0;
	#subtitles: SubtitleRenderer | null = null;
	#subtitle: SubtitleTrack | null = null;
	#events = new Emitter<PlayerEvents>();
	#abort = new AbortController();
	/** Releases the hold on the plan's tracks. */
	#release: () => void = () => {};

	constructor(container: HTMLElement, options: HlsOptions = {}) {
		this.#container = container;
		this.#options = options;
	}

	on<E extends keyof PlayerEvents>(event: E, cb: (e: PlayerEvents[E]) => void): () => void {
		return this.#events.on(event, cb);
	}

	get durationMs(): number {
		return this.#plan?.duration_ms ?? 0;
	}

	async load(plan: PlaybackPlan, startMs: number): Promise<void> {
		if (!plan.url || !plan.session_id) throw new Error('HLS adapter needs an HLS plan');
		this.#plan = plan;
		this.#offsetMs = plan.stream_offset_ms;
		this.#events.emit('state', 'loading');

		const video = createVideoElement(this.#options.poster);
		this.#listen(video);
		this.#container.append(video);
		this.#video = video;
		// subtitles come as WebVTT from the plan, never from the stream
		this.#release = holdPlanTracks(video, plan);
		this.#subtitles = new SubtitleRenderer(this.#container, () => this.#position());
		this.setSubtitle(plan.subtitles.find((s) => s.selected) ?? null);
		await this.#attach(new URL(plan.url, location.href).href);
		if (startMs > this.#offsetMs) await this.seek(startMs);
	}

	async #attach(url: string) {
		const video = this.#video;
		if (!video) return;
		if (video.canPlayType(NATIVE_HLS)) {
			video.src = url;
			return;
		}
		if (!this.#hls) {
			const { default: HlsJs } = await import('hls.js');
			if (!HlsJs.isSupported()) throw new Error('This browser cannot play HLS streams');
			// the playlist grows while ffmpeg works (looks live to hls.js): start at its beginning,
			// not at the "live edge"
			const buffer = this.#options.buffer ?? DESKTOP_BUFFER;
			const hls = new HlsJs({
				enableWorker: true,
				lowLatencyMode: false,
				startPosition: 0,
				// defaults are 30 s / 60 MB ahead: a 4K remux has only a few seconds in reserve
				maxBufferLength: buffer.aheadSeconds,
				maxMaxBufferLength: buffer.aheadSeconds,
				maxBufferSize: buffer.maxMb * 1000 * 1000,
				// played video is freed (default keeps all of it), a short jump back still is local
				backBufferLength: 30
			});
			hls.on(HlsJs.Events.ERROR, (_, data) => {
				if (!data.fatal) return;
				this.#events.emit('state', 'error');
				this.#events.emit('error', { message: data.details });
			});
			hls.attachMedia(video);
			this.#hls = hls;
		}
		this.#hls.loadSource(url);
	}

	#listen(video: HTMLVideoElement) {
		const signal = this.#abort.signal;
		const on = (type: string, fn: () => void) => video.addEventListener(type, fn, { signal });
		on('timeupdate', () => this.#events.emit('time', { positionMs: this.#position(), durationMs: this.durationMs }));
		on('playing', () => this.#events.emit('state', 'playing'));
		on('pause', () => this.#events.emit('state', 'paused'));
		on('waiting', () => this.#events.emit('state', 'buffering'));
		on('ended', () => {
			this.#events.emit('state', 'ended');
			this.#events.emit('ended', undefined);
		});
		on('error', () => {
			this.#events.emit('state', 'error');
			this.#events.emit('error', { message: video.error?.message || 'Playback failed' });
		});
	}

	#position(): number {
		return this.#offsetMs + (this.#video?.currentTime ?? 0) * 1000;
	}

	/** Seconds of the stream already generated (and therefore seekable). */
	#generatedEnd(): number {
		const ranges = this.#video?.seekable;
		return ranges && ranges.length > 0 ? ranges.end(ranges.length - 1) : 0;
	}

	play() {
		void this.#video?.play();
	}

	pause() {
		this.#video?.pause();
	}

	async seek(ms: number): Promise<void> {
		const video = this.#video;
		const plan = this.#plan;
		if (!video || !plan?.url) return;
		const target = Math.max(0, Math.min(ms, this.durationMs || ms));
		const relative = (target - this.#offsetMs) / 1000;
		if (relative >= 0 && relative <= this.#generatedEnd()) {
			video.currentTime = relative;
			return;
		}
		// outside the generated range: the server restarts ffmpeg at the new position
		this.#events.emit('state', 'buffering');
		const res = await fetch(sessionUrl(plan.url, '/seek'), {
			method: 'POST',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ position_ms: Math.round(target) }),
			signal: this.#abort.signal
		});
		if (!res.ok) throw new Error(`Seek failed (${res.status})`);
		const { stream_offset_ms } = (await res.json()) as { stream_offset_ms: number };
		// the new playlist starts at 0 again: drop the old one with its buffer (otherwise the
		// element keeps playing the old media at the old time while the position shows the new
		// offset), then load it into a fresh media source
		this.#hls?.destroy();
		this.#hls = null;
		video.removeAttribute('src');
		video.load();
		this.#offsetMs = stream_offset_ms;
		await this.#attach(new URL(plan.url, location.href).href);
		void video.play();
	}

	async setAudio(_option: AudioOption): Promise<void> {
		// the stream has a single audio track; another track needs a new plan
	}

	setSubtitle(track: SubtitleTrack | null) {
		// HLS carries no subtitles; the server delivers them as WebVTT files (server spec 5.13)
		this.#subtitle = track?.url ? track : null;
		this.#subtitles?.load(this.#subtitle?.url ?? null).catch((e) => {
			if (e instanceof DOMException && e.name === 'AbortError') return;
			this.#events.emit('error', { message: e instanceof Error ? e.message : String(e) });
		});
		this.#events.emit('tracks', undefined);
	}

	extras(): null {
		return null;
	}

	subtitle(): SubtitleTrack | null {
		return this.#subtitle;
	}

	tracks() {
		// one audio track per stream
		return { audioLanguage: this.#plan?.audio?.language ?? null, subtitleLanguage: this.#subtitle?.language ?? null };
	}

	async destroy(): Promise<void> {
		this.#abort.abort();
		this.#release();
		this.#events.clear();
		this.#hls?.destroy();
		this.#hls = null;
		this.#subtitles?.destroy();
		this.#subtitles = null;
		const video = this.#video;
		this.#video = null;
		if (video) {
			video.pause();
			video.removeAttribute('src');
			video.load();
			video.remove();
		}
		// end the session right away instead of waiting for the idle timeout
		const url = this.#plan?.url;
		if (url) void fetch(sessionUrl(url, ''), { method: 'DELETE', keepalive: true }).catch(() => {});
	}
}
