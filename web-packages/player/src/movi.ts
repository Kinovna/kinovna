// movi-player adapter: direct play of MKV/MP4 (HEVC, AV1, DTS, TrueHD, PGS, ASS) in the browser.

import type { MoviElement } from 'movi-player/element';
import { SubtitleRenderer } from './subtitles';
import { Emitter, embeddedIndex, type AudioOption, type PlaybackPlan, type PlayerAdapter, type PlayerEvents, type SubtitleTrack } from './types';

export interface MoviOptions {
	title?: string;
	poster?: string;
}

/** Registers `<movi-player>` once. The slim build loads the cacheable `movi.wasm` separately. */
let registered: Promise<string> | null = null;
function register(): Promise<string> {
	registered ??= Promise.all([import('movi-player/element/slim'), import('movi-player/movi.wasm?url')]).then(
		([, wasm]) => wasm.default
	);
	return registered;
}

export class MoviAdapter implements PlayerAdapter {
	readonly kind = 'movi' as const;
	#container: HTMLElement;
	#options: MoviOptions;
	#el: MoviElement | null = null;
	#plan: PlaybackPlan | null = null;
	#subtitles: SubtitleRenderer | null = null;
	#subtitle: SubtitleTrack | null = null;
	#events = new Emitter<PlayerEvents>();
	#abort = new AbortController();

	constructor(container: HTMLElement, options: MoviOptions = {}) {
		this.#container = container;
		this.#options = options;
	}

	on<E extends keyof PlayerEvents>(event: E, cb: (e: PlayerEvents[E]) => void): () => void {
		return this.#events.on(event, cb);
	}

	async load(plan: PlaybackPlan, startMs: number): Promise<void> {
		if (plan.method !== 'direct' || !plan.url) throw new Error('movi-player plays direct plans only');
		this.#plan = plan;
		this.#events.emit('state', 'loading');
		const wasmUrl = await register();
		if (this.#abort.signal.aborted) return;

		const el = document.createElement('movi-player') as MoviElement;
		el.setAttribute('wasmurl', wasmUrl);
		el.setAttribute('controls', '');
		el.setAttribute('autoplay', '');
		el.setAttribute('playsinline', '');
		el.setAttribute('theme', 'dark');
		el.style.width = '100%';
		el.style.height = '100%';
		if (this.#options.title) el.title = this.#options.title;
		if (this.#options.poster) el.setAttribute('poster', this.#options.poster);
		if (startMs > 0) el.startat = startMs / 1000;
		this.#listen(el);
		el.src = new URL(plan.url, location.href).href;
		this.#container.append(el);
		this.#el = el;
		this.#subtitles = new SubtitleRenderer(this.#container, () => el.currentTime * 1000);
	}

	#listen(el: MoviElement) {
		const signal = this.#abort.signal;
		const on = (type: string, fn: (e: Event) => void) => el.addEventListener(type, fn, { signal });
		on('timeupdate', () =>
			this.#events.emit('time', { positionMs: el.currentTime * 1000, durationMs: (el.duration || 0) * 1000 })
		);
		on('playing', () => this.#events.emit('state', 'playing'));
		on('pause', () => this.#events.emit('state', 'paused'));
		on('waiting', () => this.#events.emit('state', 'buffering'));
		on('ended', () => {
			this.#events.emit('state', 'ended');
			this.#events.emit('ended', undefined);
		});
		on('errordisplay', (e) => {
			const detail = (e as CustomEvent<{ title?: string; message?: string }>).detail;
			this.#events.emit('state', 'error');
			this.#events.emit('error', { message: detail?.message || detail?.title || 'Playback failed' });
		});
		on('trackschange', () => this.#events.emit('tracks', undefined));
		// the plan's choice wins over the file's default flags
		on('loadedmetadata', () => this.#applyPlan());
	}

	#applyPlan() {
		const plan = this.#plan;
		if (!plan) return;
		const audio = plan.audio_options.find((o) => o.stream === plan.audio?.source_stream);
		if (audio) void this.setAudio(audio);
		this.setSubtitle(plan.subtitles.find((s) => s.selected) ?? null);
	}

	play() {
		void this.#el?.play();
	}

	pause() {
		this.#el?.pause();
	}

	seek(ms: number): Promise<void> {
		const el = this.#el;
		if (!el) return Promise.resolve();
		return new Promise((resolve) => {
			el.addEventListener('seeked', () => resolve(), { once: true, signal: this.#abort.signal });
			el.currentTime = ms / 1000;
		});
	}

	async setAudio(option: AudioOption): Promise<void> {
		const tracks = this.#el?.audioTracks ?? [];
		const track = tracks.find((t) => t.trackId === option.stream);
		if (track && !track.enabled) track.enabled = true;
	}

	setSubtitle(track: SubtitleTrack | null) {
		const list = this.#el?.textTracks;
		if (!list || !this.#plan) return;
		this.#subtitle = track;
		// mirrored text tracks follow the order of embedded subtitle streams; external files
		// are drawn by the subtitle renderer
		const embedded = this.#plan.subtitles.filter((s) => embeddedIndex(s) !== null);
		const position = track && !track.url ? embedded.findIndex((s) => s.id === track.id) : -1;
		for (let i = 0; i < list.length; i++) {
			list[i].mode = i === position ? 'showing' : 'disabled';
		}
		this.#subtitles?.load(track?.url ?? null).catch((e) => {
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
		const audio = this.#el?.audioTracks.find((t) => t.enabled);
		const planAudio = this.#plan?.audio?.language ?? null;
		// movi-player's own menu can switch embedded tracks too
		const list = this.#el?.textTracks;
		let subtitle: string | null = this.#subtitle?.url ? (this.#subtitle.language ?? null) : null;
		for (let i = 0; list && i < list.length; i++) {
			if (list[i].mode === 'showing') subtitle = list[i].language || null;
		}
		return { audioLanguage: audio?.language || planAudio, subtitleLanguage: subtitle };
	}

	async destroy(): Promise<void> {
		this.#abort.abort();
		this.#events.clear();
		this.#subtitles?.destroy();
		this.#subtitles = null;
		const el = this.#el;
		this.#el = null;
		if (el) {
			el.pause();
			el.remove();
		}
	}
}
