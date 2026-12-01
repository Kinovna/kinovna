// mpv adapter for the desktop app: mpv runs as a separate process (macOS with the video inside the
// window: libmpv in the app), controlled through the Tauri commands `player_load`, `player_command`
// and `player_stop` (clients/desktop/src-tauri/src/mpv.rs).
// Everything mpv reports arrives as the Tauri event `mpv`.

import { desktopShell, devicePlatform, t } from '@kinovna/core';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import {
	Emitter,
	embeddedIndex,
	type AudioOption,
	type Chapter,
	type PlaybackPlan,
	type PlayerExtras,
	type SubtitleStyle,
	type PlayerAdapter,
	type PlayerEvents,
	type SubtitleTrack
} from './types';
import { onSubtitleAppearance, subtitleAppearance } from './appearance';

/**
 * Video inside the app window below the (then transparent) page, the app's own controls lie over
 * it: Windows (mpv.exe draws into the window) and macOS with libmpv. Elsewhere mpv opens its own
 * full-screen window with its OSD. The desktop app says which (`embed`); older apps did not.
 */
export function mpvEmbedded(): boolean {
	const shell = desktopShell();
	if (!shell) return false;
	return shell.embed ?? devicePlatform() === 'windows';
}

export interface MpvOptions {
	/** Video inside the app window (`mpvEmbedded()`). */
	embed?: boolean;
	/** Window title and OSD title. */
	title?: string;
	/** An episode follows: the OSD offers it at the end and emits `next`. */
	next?: boolean;
	/** Texts for the OSD script (`%d` = seconds). */
	texts?: { next_in: string; hint: string };
}

type MpvEvent =
	| { type: 'property'; load: number; name: string; value: unknown }
	| { type: 'event'; load: number; name: string; data: Record<string, unknown> }
	| { type: 'exit'; load: number; code: number | null; expected: boolean; message: string | null };

interface MpvTrack {
	id: number;
	type: 'video' | 'audio' | 'sub';
	'ff-index'?: number;
	lang?: string;
	title?: string;
	selected?: boolean;
	external?: boolean;
	'external-filename'?: string;
}

/** Waiting before mpv is stopped after the adapter is destroyed: the next episode reuses the window. */
const STOP_GRACE_MS = 1500;
let pendingStop: ReturnType<typeof setTimeout> | undefined;
let loadCounter = 0;

/** Volume is remembered across titles (mpv starts at 100 with every new process). */
const VOLUME_KEY = 'kinovna.mpv.volume';

/** Stored setting merged over the defaults (a broken value gives the defaults). */
function stored<T extends object>(key: string, defaults: T): T {
	try {
		const value = JSON.parse(localStorage.getItem(key) ?? 'null');
		return value && typeof value === 'object' ? { ...defaults, ...value } : defaults;
	} catch {
		return defaults;
	}
}

/** mpv options for a subtitle style (applies to text subtitles; ASS keeps its own styles). */
function styleProperties(style: SubtitleStyle): [string, unknown][] {
	const edges: Record<SubtitleStyle['edge'], [string, number, number]> = {
		outline: ['outline-and-shadow', 3, 1],
		shadow: ['outline-and-shadow', 0, 3],
		box: ['background-box', 2, 0],
		none: ['outline-and-shadow', 0, 0]
	};
	const [borderStyle, borderSize, shadow] = edges[style.edge];
	return [
		['sub-scale', style.scale],
		['sub-color', style.color],
		['sub-bold', style.bold],
		['sub-pos', style.position],
		['sub-border-style', borderStyle],
		['sub-border-size', borderSize],
		['sub-shadow-offset', shadow],
		['sub-back-color', '#B0000000']
	];
}

const absolute = (url: string) => new URL(url, location.href).href;
const command = (args: unknown[]) => invoke<unknown>('player_command', { args });
/** Fire-and-forget command (a failed track switch must not break playback). */
const send = (args: unknown[]) => void command(args).catch((e) => console.warn('mpv:', e));

export class MpvAdapter implements PlayerAdapter, PlayerExtras {
	readonly kind = 'mpv' as const;
	#options: MpvOptions;
	#events = new Emitter<PlayerEvents>();
	#plan: PlaybackPlan | null = null;
	/** Id of this load; events of other loads (previous file, other adapter) are ignored. */
	#load = 0;
	/** HLS: media time at the start of the stream. */
	#offset = 0;
	#unlisten: UnlistenFn | null = null;
	#loaded = false;
	#paused = false;
	#buffering = false;
	#ended = false;
	#exited = false;
	#destroyed = false;
	#position = 0;
	#duration = 0;
	#tracks: MpvTrack[] = [];
	#subtitle: SubtitleTrack | null = null;
	#volume = stored(VOLUME_KEY, { level: 100, muted: false });
	#offStyle: () => void = () => {};
	#speed = 1;
	#chapters: Chapter[] = [];
	#subDelayMs = 0;

	constructor(options: MpvOptions = {}) {
		this.#options = options;
	}

	on<E extends keyof PlayerEvents>(event: E, cb: (e: PlayerEvents[E]) => void): () => void {
		return this.#events.on(event, cb);
	}

	async load(plan: PlaybackPlan, startMs: number): Promise<void> {
		if (!plan.url) throw new Error('mpv needs a playable plan');
		clearTimeout(pendingStop);
		this.#plan = plan;
		this.#offset = plan.stream_offset_ms;
		this.#position = startMs;
		this.#duration = plan.duration_ms ?? 0;
		this.#load = Date.now() * 1000 + (++loadCounter % 1000);
		this.#events.emit('state', 'loading');
		this.#unlisten = await listen<MpvEvent>('mpv', (e) => this.#handle(e.payload));
		if (this.#destroyed) {
			this.#unlisten();
			return;
		}
		const loading = invoke('player_load', {
			plan: {
				...plan,
				url: absolute(plan.url),
				subtitles: plan.subtitles.map((s) => ({ ...s, url: s.url ? absolute(s.url) : null }))
			},
			startMs: Math.max(0, startMs - this.#offset),
			options: { title: this.#options.title ?? null, loadId: this.#load, embed: this.#options.embed === true }
		});
		await loading.catch((e) => {
			// mpv is bundled on Windows; elsewhere it comes from the system package manager
			if (e === 'mpv_missing') {
				const install = devicePlatform() === 'macos' ? 'brew install mpv' : 'sudo apt install mpv';
				throw new Error(t('desktop.mpvMissing', { install }));
			}
			throw e instanceof Error ? e : new Error(String(e));
		});
	}

	#handle(e: MpvEvent) {
		if (e.load !== this.#load || this.#destroyed) return;
		if (e.type === 'event') this.#event(e.name, e.data);
		else if (e.type === 'property') {
			// values before `file-loaded` may still belong to the previous file
			if (this.#loaded) this.#property(e.name, e.value);
		} else this.#exit(e);
	}

	#event(name: string, data: Record<string, unknown>) {
		switch (name) {
			case 'file-loaded':
				this.#loaded = true;
				void this.#applyPlan();
				break;
			case 'playback-restart':
				this.#buffering = false;
				this.#emitState();
				break;
			case 'end-file':
				if (data.reason === 'eof' && this.#loaded) {
					this.#ended = true;
					this.#events.emit('state', 'ended');
					this.#events.emit('ended', undefined);
				} else if (data.reason === 'error') {
					this.#events.emit('state', 'error');
					this.#events.emit('error', { message: String(data.file_error ?? 'Playback failed') });
					void invoke('player_stop');
				}
				break;
			case 'client-message':
				if (Array.isArray(data.args) && data.args[0] === 'kinovna-next') this.#events.emit('next', undefined);
				break;
		}
	}

	#property(name: string, value: unknown) {
		switch (name) {
			case 'time-pos':
				if (typeof value !== 'number') return;
				this.#position = this.#offset + value * 1000;
				this.#events.emit('time', { positionMs: this.#position, durationMs: this.#duration });
				break;
			case 'duration':
				if (typeof value !== 'number') return;
				// direct play: mpv knows best; HLS only covers the stream from the offset
				this.#duration = this.#offset === 0 ? value * 1000 : (this.#plan?.duration_ms ?? this.#offset + value * 1000);
				break;
			case 'pause':
				this.#paused = value === true;
				this.#emitState();
				break;
			case 'paused-for-cache':
				this.#buffering = value === true;
				this.#emitState();
				break;
			case 'track-list':
				this.#tracks = Array.isArray(value) ? (value as MpvTrack[]) : [];
				this.#syncSubtitle();
				break;
			case 'chapter-list':
				this.#chapters = (Array.isArray(value) ? (value as { title?: string; time: number }[]) : []).map((c, i) => ({
					title: c.title || String(i + 1),
					startMs: this.#offset + c.time * 1000
				}));
				this.#events.emit('extras', undefined);
				break;
			case 'volume':
			case 'mute':
			case 'speed':
				if (name === 'volume' && typeof value === 'number') this.#volume = { ...this.#volume, level: Math.round(value) };
				if (name === 'mute') this.#volume = { ...this.#volume, muted: value === true };
				if (name === 'speed' && typeof value === 'number') this.#speed = value;
				this.#events.emit('extras', undefined);
				break;
		}
	}

	#exit(e: Extract<MpvEvent, { type: 'exit' }>) {
		this.#exited = true;
		if (e.expected) return;
		if (e.code === 0) {
			this.#events.emit('closed', undefined);
		} else {
			this.#events.emit('state', 'error');
			this.#events.emit('error', { message: e.message ?? `mpv stopped (${e.code ?? 'killed'})`, recoverable: true });
		}
	}

	#emitState() {
		if (!this.#loaded || this.#ended) return;
		this.#events.emit('state', this.#buffering ? 'buffering' : this.#paused ? 'paused' : 'playing');
	}

	/**
	 * After loading: the plan's audio and subtitles win over the file's default flags. Failures
	 * here only cost the preferred tracks or the OSD prompt, playback itself keeps going.
	 */
	async #applyPlan() {
		const plan = this.#plan;
		if (!plan) return;
		const warn = (e: unknown) => console.warn('mpv:', e);
		const list = await command(['get_property', 'track-list']).catch(warn);
		this.#tracks = Array.isArray(list) ? (list as MpvTrack[]) : [];
		const audio = plan.audio_options.find((o) => o.stream === plan.audio?.source_stream);
		if (audio) await this.setAudio(audio).catch(warn);
		this.setSubtitle(plan.subtitles.find((s) => s.selected) ?? null);
		// the OSD script (kinovna.lua) is missing when mpv runs without the bundled config
		this.setVolume(this.#volume.level, this.#volume.muted);
		this.#applyStyle(subtitleAppearance());
		this.#offStyle();
		this.#offStyle = onSubtitleAppearance((style) => this.#applyStyle(style));
		const setup = { next: this.#options.next === true, texts: this.#options.texts };
		await command(['script-message-to', 'kinovna', 'setup', JSON.stringify(setup)]).catch(warn);
	}

	#mpvSubtitle(track: SubtitleTrack): MpvTrack | undefined {
		const subs = this.#tracks.filter((t) => t.type === 'sub');
		if (track.url) {
			const url = absolute(track.url);
			return subs.find((t) => t.external && t['external-filename'] === url);
		}
		const index = embeddedIndex(track);
		return subs.find((t) => !t.external && t['ff-index'] === index);
	}

	/** Follows subtitle changes made in mpv itself (uosc menu, keys). */
	#syncSubtitle() {
		const selected = this.#tracks.find((t) => t.type === 'sub' && t.selected);
		const current = this.#subtitle && this.#mpvSubtitle(this.#subtitle);
		if (selected?.id === current?.id) return;
		const plan = this.#plan?.subtitles ?? [];
		this.#subtitle = selected ? (plan.find((s) => this.#mpvSubtitle(s)?.id === selected.id) ?? null) : null;
		this.#events.emit('tracks', undefined);
	}

	play() {
		send(['set_property', 'pause', false]);
	}

	pause() {
		send(['set_property', 'pause', true]);
	}

	async seek(ms: number): Promise<void> {
		await command(['seek', Math.max(0, (ms - this.#offset) / 1000), 'absolute']);
	}

	async setAudio(option: AudioOption): Promise<void> {
		const track = this.#tracks.find((t) => t.type === 'audio' && t['ff-index'] === option.stream);
		if (track && !track.selected) await command(['set_property', 'aid', track.id]);
	}

	setSubtitle(track: SubtitleTrack | null) {
		this.#subtitle = track;
		const mpvTrack = track && this.#mpvSubtitle(track);
		if (!track) send(['set_property', 'sid', 'no']);
		else if (mpvTrack) send(['set_property', 'sid', mpvTrack.id]);
		else if (track.url) send(['sub-add', absolute(track.url), 'select', track.title ?? '', track.language ?? '']);
		this.#events.emit('tracks', undefined);
	}

	extras(): PlayerExtras {
		return this;
	}

	volume() {
		return this.#volume;
	}

	setVolume(level: number, muted: boolean) {
		this.#volume = { level: Math.round(Math.min(Math.max(level, 0), 130)), muted };
		localStorage.setItem(VOLUME_KEY, JSON.stringify(this.#volume));
		send(['set_property', 'volume', this.#volume.level]);
		send(['set_property', 'mute', muted]);
		this.#events.emit('extras', undefined);
	}

	speed() {
		return this.#speed;
	}

	setSpeed(speed: number) {
		this.#speed = speed;
		send(['set_property', 'speed', speed]);
		this.#events.emit('extras', undefined);
	}

	chapters() {
		return this.#chapters;
	}

	subtitleDelay() {
		return this.#subDelayMs;
	}

	setSubtitleDelay(delayMs: number) {
		this.#subDelayMs = delayMs;
		send(['set_property', 'sub-delay', delayMs / 1000]);
		this.#events.emit('extras', undefined);
	}

	#applyStyle(style: SubtitleStyle) {
		for (const [name, value] of styleProperties(style)) send(['set_property', name, value]);
	}

	subtitle(): SubtitleTrack | null {
		return this.#subtitle;
	}

	tracks() {
		const audio = this.#tracks.find((t) => t.type === 'audio' && t.selected);
		return {
			audioLanguage: audio?.lang ?? this.#plan?.audio?.language ?? null,
			subtitleLanguage: this.#subtitle?.language ?? null
		};
	}

	async destroy(): Promise<void> {
		this.#destroyed = true;
		this.#offStyle();
		this.#unlisten?.();
		this.#unlisten = null;
		this.#events.clear();
		// a new load within the grace period keeps the mpv window (next episode)
		if (!this.#exited) {
			clearTimeout(pendingStop);
			pendingStop = setTimeout(() => void invoke('player_stop'), STOP_GRACE_MS);
		}
	}
}
