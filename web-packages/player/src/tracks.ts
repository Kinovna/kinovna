// Keeps the media element on the tracks the playback plan chose. The server picks audio and
// subtitles (user settings, the title's remembered choice, an explicit pick in the player); the
// platform player (webOS, Tizen, Safari) would otherwise pick on its own: the file's default/forced flags or
// the TV's system language, also after the metadata arrived (when the adapter already chose).
//
// - text tracks: every track the pipeline exposes (in-band MKV/MP4 subtitles, captions in a
//   stream) stays disabled; subtitles come from the plan as WebVTT drawn by SubtitleRenderer
// - audio (direct playback only, HLS carries the one chosen track): the plan's stream stays the
//   only enabled one, whenever the list fills or the TV switches tracks

import type { PlaybackPlan } from './types';

interface MediaTrackList extends EventTarget {
	readonly length: number;
	[index: number]: { enabled: boolean };
}

/** Position of the plan's audio stream among the file's audio tracks, `null` = nothing to hold. */
function audioIndex(plan: PlaybackPlan): number | null {
	if (plan.method !== 'direct' || !plan.audio) return null;
	const streams = plan.audio_options.map((o) => o.stream).sort((a, b) => a - b);
	const index = streams.indexOf(plan.audio.source_stream);
	return index < 0 ? null : index;
}

/**
 * Holds the plan's tracks on `video`; returns the release. Listeners are removed by hand: TV
 * browsers (Chromium 63-87) ignore the `signal` option of `addEventListener`.
 */
export function holdPlanTracks(video: HTMLVideoElement, plan: PlaybackPlan): () => void {
	const off: (() => void)[] = [];
	const listen = (target: EventTarget, types: string[], fn: () => void) => {
		for (const type of types) {
			target.addEventListener(type, fn);
			off.push(() => target.removeEventListener(type, fn));
		}
		fn();
	};

	const text = video.textTracks;
	if (text) {
		listen(text, ['addtrack', 'change'], () => {
			for (let i = 0; i < text.length; i++) if (text[i].mode !== 'disabled') text[i].mode = 'disabled';
		});
	}

	const audio = (video as HTMLVideoElement & { audioTracks?: MediaTrackList }).audioTracks;
	const index = audioIndex(plan);
	if (audio && index !== null) {
		const hold = () => {
			if (audio.length < 2 || index >= audio.length) return;
			// only what differs: setting `enabled` fires `change` again
			for (let i = 0; i < audio.length; i++) {
				const on = i === index;
				if (audio[i].enabled !== on) audio[i].enabled = on;
			}
		};
		listen(audio, ['addtrack', 'change'], hold);
		listen(video, ['loadedmetadata', 'playing'], hold);
	}

	return () => {
		for (const fn of off) fn();
	};
}
