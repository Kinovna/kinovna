// Look of text subtitles (SRT, WebVTT) shared by all adapters: the user's setting from the server
// (`/me/subtitle-style`), applied live by whichever player is open. ASS keeps its own styles.

import { DEFAULT_SUBTITLE_STYLE, type SubtitleStyle } from './types';

let current: SubtitleStyle = DEFAULT_SUBTITLE_STYLE;
const listeners = new Set<(style: SubtitleStyle) => void>();

/** The style in effect. */
export function subtitleAppearance(): SubtitleStyle {
	return current;
}

/** Sets the style (missing fields = defaults) and applies it to open players. */
export function setSubtitleAppearance(style: Partial<SubtitleStyle>) {
	current = { ...DEFAULT_SUBTITLE_STYLE, ...style };
	for (const listener of listeners) listener(current);
}

/** Calls `fn` on every change; returns the unsubscribe. */
export function onSubtitleAppearance(fn: (style: SubtitleStyle) => void): () => void {
	listeners.add(fn);
	return () => listeners.delete(fn);
}

/**
 * Inline CSS of one subtitle line for a base font size (px). Plain properties only: TV
 * browsers (Chromium 63+) lack newer CSS.
 */
export function subtitleLineCss(style: SubtitleStyle, basePx: number): string {
	const size = Math.round(basePx * style.scale);
	const edge = {
		outline: 'text-shadow:-2px -2px 0 #000,2px -2px 0 #000,-2px 2px 0 #000,2px 2px 0 #000,0 0 4px #000;',
		shadow: 'text-shadow:2px 2px 4px rgba(0,0,0,.9);',
		box: 'background:rgba(0,0,0,.65);',
		none: ''
	}[style.edge];
	return (
		`color:${style.color};font-size:${size}px;font-weight:${style.bold ? 700 : 400};` +
		'line-height:1.3;white-space:pre-wrap;padding:.1em .45em;border-radius:4px;margin-top:2px;' +
		edge
	);
}

/** Distance of the subtitle block from the bottom edge (percent of the height). */
export function subtitleBottom(style: SubtitleStyle): number {
	// 100 = the usual place above the bottom edge, 50 = about the middle
	return 8 + (100 - style.position) * 0.84;
}
