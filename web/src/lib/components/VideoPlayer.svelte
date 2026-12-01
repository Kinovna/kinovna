<script lang="ts">
	import { HlsAdapter, MoviAdapter, MpvAdapter, mpvEmbedded, type PlaybackPlan, type PlayerAdapter } from '@kinovna/player';
	import { exitFullscreen, toggleFullscreen } from '@kinovna/desktop';
	import { errorMessage, formatClock, isDesktop, t } from '@kinovna/core';
	import { Button, Spinner, toast } from '@kinovna/ui';
	import { ArrowLeft, CircleAlert, MonitorPlay, RotateCcw } from '@lucide/svelte';
	import { WatchReporter } from '#lib/watch-reporter.ts';
	import PlayerControls from './PlayerControls.svelte';
	import SkipSegment from './SkipSegment.svelte';
	import SubtitleMenu from './SubtitleMenu.svelte';
	import type { Snippet } from 'svelte';

	let {
		plan,
		itemId,
		title,
		poster,
		back,
		onended,
		onnext,
		onclosed,
		onretry,
		toolbar
	}: {
		plan: PlaybackPlan;
		/** Item being played (watch state is reported for it). */
		itemId: string;
		title?: string;
		poster?: string | null;
		/** Where the back button leads (top bar). */
		back?: string;
		onended?: () => void;
		/** The external player (mpv OSD) asks for the next episode. */
		onnext?: () => void;
		/** The external player window was closed. */
		onclosed?: () => void;
		/** Plays the plan again from `positionMs` (after a failure). */
		onretry?: (positionMs: number) => void;
		/** Extra controls in the top bar (version picker, extension actions); gets the current
		 * position and a function that pauses playback (before a dialog opens). */
		toolbar?: Snippet<[number, () => void]>;
	} = $props();

	const desktop = isDesktop();
	/** Desktop (Windows, macOS with libmpv): mpv draws the video inside this window, below the transparent page. */
	const embedded = mpvEmbedded();
	/** mpv in its own full-screen window (desktop elsewhere): this window shows what plays. */
	const external = desktop && !embedded;
	let root: HTMLElement | null = null;
	let loading = $state(true);
	let failure = $state<string | null>(null);
	/** Last reported position (continue after a failure from here). */
	let position = $state(0);
	/** Control bar shown (hidden while playing and the mouse rests). */
	let controlsVisible = $state(true);
	/** Adapter without its own player UI: HLS in the page, mpv in its own window. */
	let controlled = $state.raw<PlayerAdapter | null>(null);
	/** movi-player: its menu lists embedded tracks only, external files get our picker. */
	let movi = $state.raw<PlayerAdapter | null>(null);
	/** Player in this page (segment skipping); not mpv in a separate window. */
	let active = $state.raw<PlayerAdapter | null>(null);
	let hasExternal = $derived(plan.subtitles.some((s) => s.url && s.available));
	let moviSubtitles = $derived(Boolean(movi && hasExternal && !failure && !loading));

	function createAdapter(node: HTMLElement): PlayerAdapter {
		if (desktop) {
			return new MpvAdapter({
				embed: embedded,
				title,
				next: Boolean(plan.next_item_id),
				texts: { next_in: t('player.nextIn', { seconds: '%d' }), hint: t('desktop.nextHint') }
			});
		}
		if (plan.method === 'direct') return new MoviAdapter(node, { title, poster: poster ?? undefined });
		return new HlsAdapter(node, { poster: poster ?? undefined });
	}

	/** Pauses whichever player plays (an extension dialog opens over it). */
	function pause() {
		(active ?? controlled ?? movi)?.pause();
	}

	/** Fullscreen: the app window on the desktop, the player element in a browser. */
	function fullscreen() {
		if (desktop) void toggleFullscreen();
		else if (document.fullscreenElement) void document.exitFullscreen();
		else void root?.requestFullscreen();
	}

	/** The page turns transparent so that the video below it shows through. */
	function underlay(_node: HTMLElement) {
		document.documentElement.classList.add('video-underlay');
		return () => {
			document.documentElement.classList.remove('video-underlay');
			void exitFullscreen();
		};
	}

	/** Mounts a fresh adapter for every plan; the cleanup destroys it (navigation, new plan). */
	function mount(node: HTMLElement) {
		const adapter = createAdapter(node);
		loading = true;
		failure = null;
		position = plan.resume_ms;
		controlled = adapter.kind === 'movi' ? null : adapter;
		active = external ? null : adapter;
		movi = adapter.kind === 'movi' ? adapter : null;
		const reporter = new WatchReporter(itemId, plan, adapter);
		const offState = adapter.on('state', (state) => {
			if (state !== 'loading') loading = false;
			reporter.state(state);
		});
		const offTime = adapter.on('time', (e) => {
			position = e.positionMs;
			reporter.time(e.positionMs, e.durationMs);
		});
		const offEnded = adapter.on('ended', () => {
			reporter.stop(true);
			onended?.();
		});
		const offError = adapter.on('error', (e) => {
			loading = false;
			failure = e.message;
		});
		const offNext = adapter.on('next', () => onnext?.());
		const offClosed = adapter.on('closed', () => {
			reporter.stop();
			onclosed?.();
		});
		// position from another device (an extension service): tell where playback continues from
		if (plan.resume_source) {
			toast.info(t('player.resumedFrom', { time: formatClock(plan.resume_ms), service: plan.resume_source }));
		}
		adapter.load(plan, plan.resume_ms).catch((e) => {
			loading = false;
			failure = e instanceof Error ? e.message : errorMessage(e);
		});
		return () => {
			reporter.stop();
			offState();
			offTime();
			offEnded();
			offError();
			offNext();
			offClosed();
			controlled = null;
			movi = null;
			active = null;
			void adapter.destroy();
		};
	}
</script>

<svelte:window onkeydown={(e) => embedded && e.key === 'Escape' && void exitFullscreen()} />

<div
	class={['relative size-full', !embedded && 'bg-black', !controlsVisible && 'cursor-none']}
	{@attach (el) => void (root = el)}
>
	<div class="size-full" {@attach mount}></div>
	{#if embedded}
		<div class="hidden" {@attach underlay}></div>
	{/if}
	{#if external && !failure}
		<!-- mpv plays in its own window; this window shows what plays and works as a remote -->
		<div class="absolute inset-0 flex items-center justify-center p-6">
			{#if poster}<img src={poster} alt="" class="absolute inset-0 size-full object-cover opacity-25" />{/if}
			<div class="relative flex max-w-lg flex-col items-center gap-3 rounded-2xl border border-line bg-surface/90 p-8 text-center shadow-2xl backdrop-blur">
				{#if loading}<Spinner size={40} />{:else}<MonitorPlay size={40} class="text-accent" />{/if}
				{#if title}<h1 class="text-xl font-semibold text-text">{title}</h1>{/if}
				<p class="text-sm text-muted">{loading ? t('desktop.starting') : t('desktop.playingExternally')}</p>
			</div>
		</div>
	{:else if loading && !failure}
		<div class="pointer-events-none absolute inset-0 flex items-center justify-center">
			<Spinner size={40} />
		</div>
	{/if}
	{#if back}
		<div
			class={[
				'absolute inset-x-0 top-0 z-10 flex items-center gap-4 bg-gradient-to-b from-black/80 to-transparent px-4 pt-4 pb-10 transition-opacity duration-300',
				!controlsVisible && 'pointer-events-none opacity-0'
			]}
		>
			<a
				href={back}
				class="inline-flex items-center gap-2 rounded-full bg-black/50 px-3 py-2 text-sm text-text backdrop-blur transition-colors hover:bg-black/70"
			>
				<ArrowLeft size={16} />{t('common.back')}
			</a>
			{#if title && controlled}<h1 class="truncate text-lg font-semibold text-text drop-shadow">{title}</h1>{/if}
			{#if toolbar || moviSubtitles}
				<!-- no backdrop-filter here: it would anchor the fixed menus to this bar instead of the window -->
				<div class="ml-auto flex items-center gap-1 rounded-full bg-black/70 text-text">
					{@render toolbar?.(position, pause)}
					{#if movi && moviSubtitles}<SubtitleMenu adapter={movi} subtitles={plan.subtitles} placement="down" />{/if}
				</div>
			{/if}
		</div>
	{/if}
	{#if controlled && !failure}
		<PlayerControls
			adapter={controlled}
			durationMs={plan.duration_ms ?? 0}
			subtitles={plan.subtitles}
			audio={desktop ? plan.audio_options : []}
			currentAudio={plan.audio?.source_stream ?? null}
			onfullscreen={external ? undefined : fullscreen}
			onnext={plan.next_item_id ? onnext : undefined}
			autohide={!external}
			bind:visible={controlsVisible}
		/>
	{/if}
	{#if active && !failure && !loading && plan.segments.length > 0}
		<SkipSegment
			segments={plan.segments}
			positionMs={position}
			onseek={(ms) => void active?.seek(ms)}
			onnext={plan.next_item_id ? onnext : undefined}
		/>
	{/if}
	{#if failure}
		<div class="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-black/80 p-6 text-center">
			<CircleAlert size={40} class="text-danger" />
			<p class="text-lg font-semibold text-text">{t('player.failed')}</p>
			<p class="max-w-md text-sm whitespace-pre-line text-muted">{failure}</p>
			{#if onretry}
				<Button variant="primary" onclick={() => onretry(position)}>
					{#snippet icon()}<RotateCcw size={16} />{/snippet}
					{position > 5000 ? t('player.continueFrom', { time: formatClock(position) }) : t('player.tryAgain')}
				</Button>
			{/if}
		</div>
	{/if}
</div>
