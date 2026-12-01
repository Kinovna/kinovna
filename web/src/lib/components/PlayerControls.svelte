<script lang="ts">
	import type { AudioOption, Chapter, PlayerAdapter, PlayerState, SubtitleTrack } from '@kinovna/player';
	import { formatClock, t } from '@kinovna/core';
	import { Spinner } from '@kinovna/ui';
	import { Gauge, ListOrdered, Maximize, Pause, Play, RotateCcw, RotateCw, SkipForward } from '@lucide/svelte';
	import { playerMenu } from '#lib/player-menu.svelte.ts';
	import AudioMenu from './AudioMenu.svelte';
	import PlayerMenu from './PlayerMenu.svelte';
	import SubtitleMenu from './SubtitleMenu.svelte';
	import VolumeControl from './VolumeControl.svelte';

	/**
	 * Control bar over the full media timeline for adapters without their own UI: HLS in the
	 * browser, mpv in the desktop app (inside the window, or as the remote of mpv's own window).
	 * Extras (volume, speed, chapters, subtitle timing) appear when the adapter offers them.
	 * With `autohide` it fades out while playing and the mouse rests; `visible` tells the parent.
	 */
	let {
		adapter,
		durationMs,
		subtitles,
		audio = [],
		currentAudio = null,
		onfullscreen,
		onnext,
		autohide = false,
		visible = $bindable(true)
	}: {
		adapter: PlayerAdapter;
		durationMs: number;
		subtitles: SubtitleTrack[];
		/** Audio tracks to choose from (picker hidden for a single one). */
		audio?: AudioOption[];
		currentAudio?: number | null;
		onfullscreen?: () => void;
		/** Plays the next episode (button shown when set). */
		onnext?: () => void;
		autohide?: boolean;
		visible?: boolean;
	} = $props();

	const HIDE_AFTER_MS = 3000;
	const SEEK_STEP_MS = 10_000;
	const VOLUME_STEP = 5;
	/** Click on the video waits this long for a second click (double click = full screen). */
	const DOUBLE_CLICK_MS = 250;
	const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2];

	let position = $state(0);
	let playerState = $state<PlayerState>('loading');
	/** Slider value while dragging (the stream is not seeked until release). */
	let dragging = $state<number | null>(null);
	/** Time under the mouse on the timeline. */
	let hover = $state<{ ms: number; x: number } | null>(null);
	let chapters = $state.raw<Chapter[]>([]);
	let speed = $state(1);
	let hideTimer: ReturnType<typeof setTimeout> | undefined;
	let clickTimer: ReturnType<typeof setTimeout> | undefined;

	let extras = $derived(adapter.extras());
	let shown = $derived(dragging ?? position);
	let playing = $derived(playerState === 'playing');
	let busy = $derived(playerState === 'buffering');
	let total = $derived(Math.max(durationMs, 1));
	let chapterOptions = $derived(chapters.map((c) => ({ value: c.startMs, label: `${formatClock(c.startMs)} · ${c.title}` })));
	let currentChapter = $derived(chapters.findLast((c) => c.startMs <= shown + 500)?.startMs ?? -1);
	let speedOptions = $derived(SPEEDS.map((s) => ({ value: s, label: s === 1 ? t('player.speedNormal') : `${s}×` })));

	/** Subscribes to the adapter; re-subscribes when a new adapter is passed in. */
	function subscribe(_node: HTMLElement) {
		const syncExtras = () => {
			chapters = adapter.extras()?.chapters() ?? [];
			speed = adapter.extras()?.speed() ?? 1;
		};
		syncExtras();
		const offTime = adapter.on('time', (e) => (position = e.positionMs));
		const offState = adapter.on('state', (s) => {
			playerState = s;
			wake();
		});
		const offExtras = adapter.on('extras', syncExtras);
		return () => {
			offTime();
			offState();
			offExtras();
			clearTimeout(hideTimer);
			clearTimeout(clickTimer);
		};
	}

	/** Shows the bar; hides it again after a while of playing without mouse movement. */
	function wake() {
		visible = true;
		clearTimeout(hideTimer);
		if (autohide && playing && dragging === null) hideTimer = setTimeout(hide, HIDE_AFTER_MS);
	}

	/** Hides the bar unless a menu is open (it is retried once the menu closes). */
	function hide() {
		if (playerMenu.open) hideTimer = setTimeout(hide, HIDE_AFTER_MS);
		else visible = false;
	}

	function toggle() {
		if (playing) adapter.pause();
		else adapter.play();
	}

	async function seekTo(ms: number) {
		position = Math.min(Math.max(0, ms), durationMs || ms);
		await adapter.seek(position);
	}

	async function commitSeek(event: Event) {
		const value = Number((event.currentTarget as HTMLInputElement).value);
		dragging = null;
		await seekTo(value);
	}

	function hoverTimeline(event: PointerEvent) {
		const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
		const ratio = Math.min(Math.max((event.clientX - rect.left) / rect.width, 0), 1);
		hover = { ms: ratio * durationMs, x: ratio * 100 };
	}

	function changeVolume(step: number) {
		if (!extras) return;
		const { level } = extras.volume();
		extras.setVolume(level + step, false);
	}

	/** Single click pauses, double click toggles full screen. */
	function clickVideo() {
		if (clickTimer) {
			clearTimeout(clickTimer);
			clickTimer = undefined;
			onfullscreen?.();
			return;
		}
		clickTimer = setTimeout(() => {
			clickTimer = undefined;
			toggle();
		}, DOUBLE_CLICK_MS);
	}

	function onkeydown(e: KeyboardEvent) {
		const target = e.target as HTMLElement | null;
		if (target && target !== document.body && target.tagName !== 'BUTTON') return;
		// buttons in a dialog above the player (extension actions) do not control playback
		if (target?.closest('dialog')) return;
		const actions: Record<string, () => void> = {
			' ': toggle,
			k: toggle,
			ArrowLeft: () => void seekTo(position - SEEK_STEP_MS),
			ArrowRight: () => void seekTo(position + SEEK_STEP_MS),
			ArrowUp: () => changeVolume(VOLUME_STEP),
			ArrowDown: () => changeVolume(-VOLUME_STEP),
			m: () => extras && extras.setVolume(extras.volume().level, !extras.volume().muted),
			f: () => onfullscreen?.(),
			n: () => onnext?.()
		};
		const action = actions[e.key];
		if (!action) return;
		e.preventDefault();
		action();
		wake();
	}
</script>

<svelte:window {onkeydown} onpointermove={wake} onpointerdown={wake} />

{#snippet iconButton(label: string, onclick: () => void, icon: typeof Play)}
	{@const Icon = icon}
	<button class="rounded-full p-2 hover:bg-white/10" {onclick} aria-label={label} title={label}><Icon size={20} /></button>
{/snippet}

<!-- clicks on the video itself -->
<button class="absolute inset-0 cursor-default" tabindex="-1" aria-label={playing ? t('player.pause') : t('player.play')} onclick={clickVideo}></button>

<div
	class={[
		'absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/90 via-black/50 to-transparent px-4 pt-16 pb-3 transition-opacity duration-300',
		!visible && 'pointer-events-none opacity-0'
	]}
	{@attach subscribe}
>
	{#if busy}
		<div class="pointer-events-none absolute inset-x-0 -top-[40vh] flex justify-center text-text"><Spinner size={40} /></div>
	{/if}
	<div class="relative" role="presentation" onpointermove={hoverTimeline} onpointerleave={() => (hover = null)}>
		{#if hover && durationMs > 0}
			<span
				class="pointer-events-none absolute -top-8 -translate-x-1/2 rounded-md bg-surface/95 px-2 py-1 font-mono text-xs text-text tabular-nums shadow"
				style:left="{hover.x}%"
			>
				{formatClock(hover.ms)}
			</span>
		{/if}
		{#each chapters as chapter (chapter.startMs)}
			{#if chapter.startMs > 0}
				<span class="pointer-events-none absolute top-1/2 h-2.5 w-0.5 -translate-y-1/2 bg-white/60" style:left="{(chapter.startMs / total) * 100}%"></span>
			{/if}
		{/each}
		<input
			type="range"
			min="0"
			max={total}
			step="1000"
			value={shown}
			aria-label={t('player.seek')}
			class="relative w-full accent-[var(--color-accent)]"
			oninput={(e) => (dragging = Number(e.currentTarget.value))}
			onchange={commitSeek}
		/>
	</div>
	<div class="mt-1 flex items-center gap-1 text-sm text-text">
		<button class="rounded-full p-2 hover:bg-white/10" onclick={toggle} aria-label={playing ? t('player.pause') : t('player.play')}>
			{#if playing}<Pause size={22} class="fill-current" />{:else}<Play size={22} class="fill-current" />{/if}
		</button>
		{@render iconButton(t('player.back10'), () => void seekTo(position - SEEK_STEP_MS), RotateCcw)}
		{@render iconButton(t('player.forward10'), () => void seekTo(position + SEEK_STEP_MS), RotateCw)}
		<VolumeControl {adapter} />
		<span class="ml-2 font-mono tabular-nums">{formatClock(shown)} / {formatClock(durationMs)}</span>
		<span class="flex-1"></span>
		{#if onnext}
			<button class="inline-flex items-center gap-1.5 rounded-full px-3 py-2 hover:bg-white/10" onclick={onnext}>
				<SkipForward size={18} />{t('player.nextEpisode')}
			</button>
		{/if}
		{#if chapters.length > 1}
			<PlayerMenu icon={ListOrdered} title={t('player.chapters')} options={chapterOptions} selected={currentChapter} onchoose={(ms) => void seekTo(ms)} />
		{/if}
		{#if extras}
			<PlayerMenu
				icon={Gauge}
				title={t('player.speed')}
				options={speedOptions}
				selected={speed}
				highlight={speed !== 1}
				onchoose={(value) => extras?.setSpeed(value)}
			/>
		{/if}
		<AudioMenu {adapter} {audio} current={currentAudio} />
		<SubtitleMenu {adapter} {subtitles} />
		{#if onfullscreen}
			{@render iconButton(t('player.fullscreen'), onfullscreen, Maximize)}
		{/if}
	</div>
</div>
