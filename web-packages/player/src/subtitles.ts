import { onSubtitleAppearance, subtitleAppearance, subtitleBottom, subtitleLineCss } from './appearance';
// External subtitles (server-converted WebVTT) drawn over any adapter's video.
//
// One renderer for all adapters: HLS streams start at an offset and movi-player has its own
// element, so cues are matched against the absolute media position the adapter reports.

export interface Cue {
	startMs: number;
	endMs: number;
	lines: string[];
}

const TIMING = /^((?:\d+:)?\d{1,2}:\d{2}[.,]\d{3})\s+-->\s+((?:\d+:)?\d{1,2}:\d{2}[.,]\d{3})/;

function parseTime(value: string): number {
	const parts = value.replace(',', '.').split(':').map(Number);
	const [h, m, s] = parts.length === 3 ? parts : [0, ...parts];
	return Math.round(((h * 60 + m) * 60 + s) * 1000);
}

/** Tags (`<i>`, `<c.yellow>`, `{\an8}`) are dropped; text is shown as plain text. */
function plain(line: string): string {
	return line
		.replace(/<[^>]*>/g, '')
		.replace(/\{\\[^}]*\}/g, '')
		.replace(/&lt;/g, '<')
		.replace(/&gt;/g, '>')
		.replace(/&nbsp;/g, ' ')
		.replace(/&amp;/g, '&');
}

export function parseVtt(text: string): Cue[] {
	const cues: Cue[] = [];
	for (const block of text.replace(/\r\n?/g, '\n').split(/\n{2,}/)) {
		const lines = block.split('\n');
		const at = lines.findIndex((l) => TIMING.test(l));
		if (at < 0) continue;
		const [, start, end] = TIMING.exec(lines[at])!;
		const body = lines.slice(at + 1).map(plain).filter((l) => l.trim() !== '');
		if (body.length) cues.push({ startMs: parseTime(start), endMs: parseTime(end), lines: body });
	}
	return cues.sort((a, b) => a.startMs - b.startMs);
}

export function activeCues(cues: Cue[], positionMs: number): Cue[] {
	return cues.filter((c) => c.startMs <= positionMs && positionMs < c.endMs);
}

export class SubtitleRenderer {
	#box: HTMLDivElement;
	#position: () => number;
	#cues: Cue[] = [];
	#shown = '';
	/** Cues on screen (redrawn when the look changes). */
	#current: Cue[] = [];
	#offStyle: () => void;
	#frame = 0;
	#abort: AbortController | null = null;

	/** `position` returns the absolute media time in ms. */
	constructor(container: HTMLElement, position: () => number) {
		this.#position = position;
		const box = document.createElement('div');
		box.setAttribute('aria-live', 'off');
		// plain properties only: TV browsers (Chromium 63+) lack inset-inline, flex gap and clamp()
		box.style.cssText =
			'position:absolute;left:0;right:0;display:flex;flex-direction:column;align-items:center;' +
			'pointer-events:none;z-index:5;text-align:center;padding:0 5%;';
		if (getComputedStyle(container).position === 'static') container.style.position = 'relative';
		container.append(box);
		this.#box = box;
		this.#place();
		// the user's look applies live (settings in the player menu)
		this.#offStyle = onSubtitleAppearance(() => {
			this.#place();
			this.#shown = '';
			this.#render(this.#current);
		});
	}

	/** Loads and starts showing a WebVTT file; `null` hides subtitles. */
	async load(url: string | null): Promise<void> {
		this.#abort?.abort();
		this.#cues = [];
		this.#render([]);
		cancelAnimationFrame(this.#frame);
		if (!url) return;
		const abort = (this.#abort = new AbortController());
		const res = await fetch(new URL(url, location.href), { signal: abort.signal });
		if (!res.ok) throw new Error(`Subtitles failed (${res.status})`);
		this.#cues = parseVtt(await res.text());
		const tick = () => {
			this.#render(activeCues(this.#cues, this.#position()));
			this.#frame = requestAnimationFrame(tick);
		};
		if (!abort.signal.aborted) tick();
	}

	#place() {
		this.#box.style.bottom = `${subtitleBottom(subtitleAppearance())}%`;
	}

	#render(cues: Cue[]) {
		this.#current = cues;
		const key = cues.map((c) => c.lines.join('\n')).join('\n');
		if (key === this.#shown) return;
		this.#shown = key;
		// 2.6 % of the player width, 16–40 px (what clamp(16px, 2.6vw, 40px) did, also on old TVs)
		const size = Math.round(Math.max(16, Math.min(40, this.#box.clientWidth * 0.026)));
		const css = subtitleLineCss(subtitleAppearance(), size);
		while (this.#box.firstChild) this.#box.removeChild(this.#box.firstChild);
		for (const cue of cues) {
			for (const line of cue.lines) {
				const span = document.createElement('span');
				span.textContent = line;
				span.style.cssText = css;
				this.#box.appendChild(span);
			}
		}
	}

	destroy() {
		this.#offStyle();
		this.#abort?.abort();
		cancelAnimationFrame(this.#frame);
		this.#box.remove();
	}
}
