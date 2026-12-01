<script lang="ts">
	import { formatDateTime, t, type Schemas } from '@kinovna/core';
	import { CalendarClock } from '@lucide/svelte';
	import TitleButtons from './TitleButtons.svelte';

	/** Countdown to an event (premiere, new episode); after it shows `endedText` or nothing. */
	let {
		title,
		at,
		text = null,
		endedText = null,
		item = null,
		image = null
	}: {
		title: string;
		at: string;
		text?: string | null;
		endedText?: string | null;
		item?: Schemas['ItemSummaryDto'] | null;
		image?: string | null;
	} = $props();

	let now = $state(Date.now());
	let target = $derived(new Date(at).getTime());
	let left = $derived(Math.max(0, target - now));
	let ended = $derived(left === 0);
	let parts = $derived([
		{ value: Math.floor(left / 86_400_000), unit: t('home.countdown.days') },
		{ value: Math.floor(left / 3_600_000) % 24, unit: t('home.countdown.hours') },
		{ value: Math.floor(left / 60_000) % 60, unit: t('home.countdown.minutes') },
		{ value: Math.floor(left / 1000) % 60, unit: t('home.countdown.seconds') }
	]);
	let background = $derived(image ?? (item?.images.backdrop ? `${item.images.backdrop}&w=1920` : null));

	/** Ticks every second while counting down; stops when the block disappears. */
	function tick(_node: HTMLElement) {
		const timer = setInterval(() => (now = Date.now()), 1000);
		return () => clearInterval(timer);
	}
</script>

{#if !ended || endedText}
	<section class="relative mb-10 overflow-hidden rounded-2xl border border-line" {@attach tick}>
		{#if background}<img src={background} alt="" class="absolute inset-0 size-full object-cover opacity-40" />{/if}
		<div class="absolute inset-0 bg-gradient-to-r from-bg via-bg/85 to-bg/40"></div>
		<div class="relative flex flex-col gap-5 p-6 md:flex-row md:items-center md:justify-between md:p-8">
			<div class="max-w-xl">
				<p class="flex items-center gap-2 text-xs font-semibold tracking-wider text-accent uppercase">
					<CalendarClock size={14} />{formatDateTime(at)}
				</p>
				<h2 class="mt-2 text-2xl font-bold text-text">{title}</h2>
				{#if ended}
					<p class="mt-2 text-sm text-text/90">{endedText}</p>
				{:else if text}
					<p class="mt-2 text-sm text-text/90">{text}</p>
				{/if}
				{#if item}<div class="mt-4"><TitleButtons {item} /></div>{/if}
			</div>
			{#if !ended}
				<div class="flex gap-2" role="timer" aria-live="off">
					{#each parts as part (part.unit)}
						<div class="flex w-16 flex-col items-center rounded-xl border border-line bg-surface/80 py-2 backdrop-blur">
							<span class="font-mono text-2xl font-bold text-text tabular-nums">{String(part.value).padStart(2, '0')}</span>
							<span class="text-[11px] text-muted">{part.unit}</span>
						</div>
					{/each}
				</div>
			{/if}
		</div>
	</section>
{/if}
