// Player abstraction shared by all web-based clients (web, desktop, LG, Tizen).

import type { Schemas } from '@kinovna/core';

export type PlaybackPlan = Schemas['PlanDto'];
export type AudioOption = Schemas['AudioOption'];
export type SubtitleTrack = Schemas['SubtitlePlanDto'];
export type CapabilityProfile = Schemas['CapabilityProfile'];

export type PlayerState = 'loading' | 'playing' | 'paused' | 'buffering' | 'ended' | 'error';

export interface PlayerEvents {
	time: { positionMs: number; durationMs: number };
	state: PlayerState;
	ended: void;
	/** `recoverable`: the player itself stopped (mpv crashed), playback can continue from the last position. */
	error: { message: string; recoverable?: boolean };
	tracks: void;
	/** External player (mpv OSD) asks for the next episode. */
	next: void;
	/** External player window was closed by the user. */
	closed: void;
	/** Volume, speed, chapters or subtitle timing changed (`PlayerExtras`). */
	extras: void;
}

export interface Chapter {
	title: string;
	startMs: number;
}

/**
 * Optional controls beyond the basic interface (mpv has them all). The player bar only shows
 * what the adapter offers.
 */
export interface PlayerExtras {
	/** Volume in percent (100 = unchanged), `muted` separately. */
	volume(): { level: number; muted: boolean };
	setVolume(level: number, muted: boolean): void;
	speed(): number;
	setSpeed(speed: number): void;
	chapters(): Chapter[];
	/** Subtitle delay in ms (positive = later), for the current title only. */
	subtitleDelay(): number;
	setSubtitleDelay(delayMs: number): void;
}

export interface SubtitleStyle {
	/** 1 = default size. */
	scale: number;
	/** `#rrggbb` */
	color: string;
	edge: 'outline' | 'shadow' | 'box' | 'none';
	/** Vertical position in percent of the screen height (100 = bottom). */
	position: number;
	bold: boolean;
}

export const DEFAULT_SUBTITLE_STYLE: SubtitleStyle = {
	scale: 1,
	color: '#ffffff',
	edge: 'outline',
	position: 100,
	bold: false
};

export interface PlayerAdapter {
	readonly kind: 'movi' | 'hls' | 'mpv' | 'video' | 'avplay';
	load(plan: PlaybackPlan, startMs: number): Promise<void>;
	play(): void;
	pause(): void;
	seek(ms: number): Promise<void>;
	/** May need a new plan (e.g. a track that has to be transcoded). */
	setAudio(option: AudioOption): Promise<void>;
	setSubtitle(track: SubtitleTrack | null): void;
	/** Subtitles chosen through `setSubtitle` (or the plan), `null` = off. */
	subtitle(): SubtitleTrack | null;
	/** Languages currently playing (ISO 639-2), reported to the server as the series preference. */
	tracks(): { audioLanguage: string | null; subtitleLanguage: string | null };
	destroy(): Promise<void>;
	/** Extra controls, `null` when the player has none. */
	extras(): PlayerExtras | null;
	on<E extends keyof PlayerEvents>(event: E, cb: (e: PlayerEvents[E]) => void): () => void;
}

/** Embedded subtitle stream index from a track ref (`emb_{file}_{index}`), `null` for external files. */
export function embeddedIndex(track: SubtitleTrack): number | null {
	const match = /^emb_[0-9a-f]+_(\d+)$/.exec(track.id);
	return match ? Number(match[1]) : null;
}

/** Minimal typed event emitter for adapters. */
export class Emitter<Events> {
	#handlers = new Map<keyof Events, Set<(e: never) => void>>();

	on<E extends keyof Events>(event: E, cb: (e: Events[E]) => void): () => void {
		let set = this.#handlers.get(event);
		if (!set) this.#handlers.set(event, (set = new Set()));
		set.add(cb as (e: never) => void);
		return () => set.delete(cb as (e: never) => void);
	}

	emit<E extends keyof Events>(event: E, payload: Events[E]) {
		for (const cb of this.#handlers.get(event) ?? []) (cb as (e: Events[E]) => void)(payload);
	}

	clear() {
		this.#handlers.clear();
	}
}
