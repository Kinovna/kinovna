<script lang="ts">
	import { LANGUAGE_CODES, languageName, t } from '@kinovna/core';
	import { ArrowLeft, X } from '@lucide/svelte';

	/** Ordered list of languages (ISO 639-2): the first has priority. Empty = `emptyLabel`. */
	let {
		label,
		hint,
		emptyLabel,
		value = $bindable([])
	}: { label: string; hint?: string; emptyLabel: string; value?: string[] } = $props();

	const uid = $props.id();
	let available = $derived(LANGUAGE_CODES.filter((code) => !value.includes(code)));

	function add(code: string) {
		if (code && !value.includes(code)) value = [...value, code];
	}

	function remove(code: string) {
		value = value.filter((c) => c !== code);
	}

	/** Moves a language one place forward (higher priority). */
	function promote(index: number) {
		if (index === 0) return;
		const next = [...value];
		[next[index - 1], next[index]] = [next[index], next[index - 1]];
		value = next;
	}
</script>

<div class="flex flex-col gap-1.5">
	<label for={uid} class="text-sm font-medium text-text">{label}</label>
	<div class="flex flex-wrap items-center gap-2">
		{#each value as code, index (code)}
			<span class="inline-flex items-center gap-1 rounded-full border border-line bg-surface-2 py-1 pr-1 pl-3 text-sm">
				<span class="text-faint tabular-nums">{index + 1}.</span>
				{languageName(code)}
				{#if index > 0}
					<button
						type="button"
						class="rounded-full p-1 text-muted hover:bg-surface-3 hover:text-text"
						aria-label={t('tracks.promote', { language: languageName(code) })}
						title={t('tracks.promote', { language: languageName(code) })}
						onclick={() => promote(index)}
					>
						<ArrowLeft size={13} />
					</button>
				{/if}
				<button
					type="button"
					class="rounded-full p-1 text-muted hover:bg-surface-3 hover:text-danger"
					aria-label={t('tracks.remove', { language: languageName(code) })}
					onclick={() => remove(code)}
				>
					<X size={13} />
				</button>
			</span>
		{:else}
			<span class="text-sm text-muted">{emptyLabel}</span>
		{/each}
		{#if available.length > 0 && value.length < 8}
			<select
				id={uid}
				class="h-8 rounded-lg border border-line bg-surface-2 px-2 text-sm text-text focus:border-accent focus:outline-none"
				value=""
				onchange={(e) => {
					add(e.currentTarget.value);
					e.currentTarget.value = '';
				}}
			>
				<option value="">{t('tracks.add')}</option>
				{#each available as code (code)}
					<option value={code}>{languageName(code)}</option>
				{/each}
			</select>
		{/if}
	</div>
	{#if hint}<p class="text-xs text-muted">{hint}</p>{/if}
</div>
