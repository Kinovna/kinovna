<script lang="ts">
	import { subtitleStyle } from '#lib/subtitle-style.svelte.ts';
	import { t, type SubtitleStyleSetting } from '@kinovna/core';
	import type { PlayerExtras } from '@kinovna/player';
	import { Bold, Minus, Plus, RotateCcw } from '@lucide/svelte';

	/**
	 * Look of text subtitles (the user's setting, the same in every app): size, colour, edge,
	 * height. With player extras (mpv) also the delay of the current title.
	 */
	let { extras = null, delayMs = 0, wide = false }: { extras?: PlayerExtras | null; delayMs?: number; wide?: boolean } = $props();

	const SIZES = [0.75, 1, 1.3, 1.6, 2, 2.5];
	const COLORS = ['#ffffff', '#fff27a', '#f5b83d', '#7ee2ff', '#9dff8a', '#ff9de2'];
	const EDGES: SubtitleStyleSetting['edge'][] = ['outline', 'shadow', 'box', 'none'];
	const POSITION_STEP = 5;
	const DELAY_STEP_MS = 100;

	let style = $derived(subtitleStyle.style);
	let changed = $derived(delayMs !== 0 || subtitleStyle.changed);

	function update(change: Partial<SubtitleStyleSetting>) {
		subtitleStyle.update(change);
	}

	function reset() {
		subtitleStyle.reset();
		extras?.setSubtitleDelay(0);
	}
</script>

{#snippet row(label: string)}
	<p class="mt-2 mb-1 text-xs font-semibold tracking-wide text-muted uppercase">{label}</p>
{/snippet}

{#snippet chip(label: string, active: boolean, onclick: () => void)}
	<button
		class={[
			'rounded-md border px-2 py-1 text-xs transition-colors',
			active ? 'border-accent bg-accent/15 text-accent' : 'border-line text-text hover:bg-white/10'
		]}
		{onclick}
	>
		{label}
	</button>
{/snippet}

{#snippet stepper(value: string, less: () => void, more: () => void, lessLabel: string, moreLabel: string)}
	<div class="flex items-center gap-1">
		<button class="rounded-md p-1 hover:bg-white/10" onclick={less} aria-label={lessLabel} title={lessLabel}><Minus size={16} /></button>
		<span class="w-20 text-center font-mono text-xs tabular-nums">{value}</span>
		<button class="rounded-md p-1 hover:bg-white/10" onclick={more} aria-label={moreLabel} title={moreLabel}><Plus size={16} /></button>
	</div>
{/snippet}

<div class={wide ? 'w-full' : 'w-72'}>
	{@render row(t('player.subtitleSize'))}
	<div class="flex flex-wrap gap-1">
		{#each SIZES as size (size)}
			{@render chip(`${Math.round(size * 100)} %`, Math.abs(style.scale - size) < 0.01, () => update({ scale: size }))}
		{/each}
	</div>

	{@render row(t('player.subtitleColor'))}
	<div class="flex items-center gap-2">
		{#each COLORS as color (color)}
			<button
				class={['size-6 rounded-full border-2 transition-transform hover:scale-110', style.color === color ? 'border-accent' : 'border-white/20']}
				style:background-color={color}
				aria-label={color}
				aria-pressed={style.color === color}
				onclick={() => update({ color })}
			></button>
		{/each}
		<button
			class={['ml-auto rounded-md p-1 hover:bg-white/10', style.bold && 'text-accent']}
			aria-label={t('player.subtitleBold')}
			title={t('player.subtitleBold')}
			aria-pressed={style.bold}
			onclick={() => update({ bold: !style.bold })}
		>
			<Bold size={16} />
		</button>
	</div>

	{@render row(t('player.subtitleEdge'))}
	<div class="flex flex-wrap gap-1">
		{#each EDGES as edge (edge)}
			{@render chip(t(`player.edge.${edge}`), style.edge === edge, () => update({ edge }))}
		{/each}
	</div>

	<div class="mt-2 flex items-center justify-between">
		<span class="text-xs font-semibold tracking-wide text-muted uppercase">{t('player.subtitlePosition')}</span>
		{@render stepper(
			`${100 - style.position} %`,
			() => update({ position: Math.min(100, style.position + POSITION_STEP) }),
			() => update({ position: Math.max(50, style.position - POSITION_STEP) }),
			t('player.lower'),
			t('player.higher')
		)}
	</div>
	{#if extras}
		<div class="flex items-center justify-between">
			<span class="text-xs font-semibold tracking-wide text-muted uppercase">{t('player.subtitleDelay')}</span>
			{@render stepper(
				t('player.subtitleDelayValue', { value: (delayMs / 1000).toFixed(1) }),
				() => extras?.setSubtitleDelay(delayMs - DELAY_STEP_MS),
				() => extras?.setSubtitleDelay(delayMs + DELAY_STEP_MS),
				t('player.earlier'),
				t('player.later')
			)}
		</div>
	{/if}

	<p class="mt-2 text-xs text-faint">{t('player.subtitleStyleHint')}</p>
	{#if changed}
		<button class="mt-2 inline-flex items-center gap-1.5 text-xs text-muted hover:text-text" onclick={reset}>
			<RotateCcw size={12} />{t('player.resetSubtitles')}
		</button>
	{/if}
</div>
