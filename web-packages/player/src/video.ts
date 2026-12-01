// Direct playback with the platform's own <video> element (`plan.method = direct`): the TV
// players of LG webOS and Samsung Tizen demux MKV/MP4/TS and decode in hardware. External
// subtitles (server-converted WebVTT) are drawn by SubtitleRenderer.

import { SubtitleRenderer } from './subtitles';
import { holdPlanTracks } from './tracks';
import { Emitter, type AudioOption, type PlaybackPlan, type PlayerAdapter, type PlayerEvents, type SubtitleTrack } from './types';

export interface VideoOptions {
	poster?: string;
}

/** Video element that fills its container (inline styles: works without any CSS framework). */
export function createVideoElement(poster?: string): HTMLVideoElement {
	const video = document.createElement('video');
	video.playsInline = true;
	video.autoplay = true;
	video.className = 'size-full bg-black object-contain';
	video.style.cssText = 'display:block;width:100%;height:100%;background:#000;object-fit:contain;';
	if (poster) video.poster = poster;
	return video;
}

export class VideoAdapter implements PlayerAdapter {
	readonly kind = 'video' as const;
	#container: HTMLElement;
	#options: VideoOptions;
	#video: HTMLVideoElement | null = null;
	#plan: PlaybackPlan | null = null;
	#subtitles: SubtitleRenderer | null = null;
	#subtitle: SubtitleTrack | null = null;
	#events = new Emitter<PlayerEvents>();
	#abort = new AbortController();
	/** Releases the hold on the plan's tracks. */
	#release: () => void = () => {};

	constructor(container: HTMLElement, options: VideoOptions = {}) {
		this.#container = container;
		this.#options = options;
	}

	on<E extends keyof PlayerEvents>(event: E, cb: (e: PlayerEvents[E]) => void): () => void {
		return this.#events.on(event, cb);
	}

	get durationMs(): number {
		const own = this.#video?.duration;
		return this.#plan?.duration_ms ?? (own && isFinite(own) ? own * 1000 : 0);
	}

	async load(plan: PlaybackPlan, startMs: number): Promise<void> {
		if (!plan.url) throw new Error('Direct playback needs a URL');
		this.#plan = plan;
		this.#events.emit('state', 'loading');
		const video = createVideoElement(this.#options.poster);
		this.#listen(video, startMs);
		this.#container.append(video);
		this.#video = video;
		// the platform must not pick its own audio or turn on in-band subtitles
		this.#release = holdPlanTracks(video, plan);
		this.#subtitles = new SubtitleRenderer(this.#container, () => this.#position());
		this.setSubtitle(plan.subtitles.find((s) => s.selected) ?? null);
		video.src = new URL(plan.url, location.href).href;
	}

	#listen(video: HTMLVideoElement, startMs: number) {
		const signal = this.#abort.signal;
		const on = (type: string, fn: () => void) => video.addEventListener(type, fn, { signal });
		on('loadedmetadata', () => {
			if (startMs > 0) video.currentTime = startMs / 1000;
			void video.play().catch(() => {});
		});
		on('timeupdate', () => this.#events.emit('time', { positionMs: this.#position(), durationMs: this.durationMs }));
		on('playing', () => this.#events.emit('state', 'playing'));
		on('pause', () => this.#events.emit('state', 'paused'));
		on('waiting', () => this.#events.emit('state', 'buffering'));
		on('seeking', () => this.#events.emit('state', 'buffering'));
		on('ended', () => {
			this.#events.emit('state', 'ended');
			this.#events.emit('ended', undefined);
		});
		on('error', () => {
			this.#events.emit('state', 'error');
			this.#events.emit('error', { message: video.error?.message || `Playback failed (${video.error?.code ?? '?'})` });
		});
	}

	#position(): number {
		return (this.#video?.currentTime ?? 0) * 1000;
	}

	play() {
		void this.#video?.play().catch(() => {});
	}

	pause() {
		this.#video?.pause();
	}

	async seek(ms: number): Promise<void> {
		const video = this.#video;
		if (!video) return;
		const end = this.durationMs || ms;
		video.currentTime = Math.max(0, Math.min(ms, end)) / 1000;
	}

	async setAudio(_option: AudioOption): Promise<void> {
		// another track is chosen by a new plan (the server decides how it can be played)
	}

	setSubtitle(track: SubtitleTrack | null) {
		this.#subtitle = track?.url ? track : null;
		this.#subtitles?.load(this.#subtitle?.url ?? null).catch((e) => {
			if (e instanceof DOMException && e.name === 'AbortError') return;
			this.#events.emit('error', { message: e instanceof Error ? e.message : String(e) });
		});
		this.#events.emit('tracks', undefined);
	}

	subtitle(): SubtitleTrack | null {
		return this.#subtitle;
	}

	tracks() {
		return { audioLanguage: this.#plan?.audio?.language ?? null, subtitleLanguage: this.#subtitle?.language ?? null };
	}

	extras(): null {
		return null;
	}

	async destroy(): Promise<void> {
		this.#abort.abort();
		this.#release();
		this.#events.clear();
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
	}
}
