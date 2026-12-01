<script lang="ts">
	import { Delete } from '@lucide/svelte';
	import { t } from '@kinovna/core';

	/** PIN entry: dots for typed digits and a numeric keypad (also the keyboard's digits). */
	let {
		value = $bindable(''),
		length = 8,
		error = null,
		disabled = false,
		onsubmit
	}: {
		value?: string;
		/** Most digits. */
		length?: number;
		error?: string | null;
		disabled?: boolean;
		/** Enter or OK. */
		onsubmit?: () => void;
	} = $props();

	const KEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9'];

	function press(digit: string) {
		if (!disabled && value.length < length) value += digit;
	}

	function erase() {
		if (!disabled) value = value.slice(0, -1);
	}

	function keydown(e: KeyboardEvent) {
		// psaní do jiného pole (heslo) PIN nemění
		const target = e.target as HTMLElement | null;
		if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
		if (/^[0-9]$/.test(e.key)) {
			e.preventDefault();
			press(e.key);
		} else if (e.key === 'Backspace') {
			e.preventDefault();
			erase();
		} else if (e.key === 'Enter' && value.length >= 4) {
			e.preventDefault();
			onsubmit?.();
		}
	}

	/** Keyboard input goes to the pad while it is shown. */
	function listen(_node: HTMLElement) {
		window.addEventListener('keydown', keydown);
		return () => window.removeEventListener('keydown', keydown);
	}
</script>

{#snippet key(label: string)}
	<button
		type="button"
		{disabled}
		class="flex h-14 items-center justify-center rounded-xl border border-line bg-surface-2 text-xl font-semibold text-text transition-colors hover:border-accent/60 hover:bg-accent/10 focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50"
		onclick={() => press(label)}
	>
		{label}
	</button>
{/snippet}

<div class="flex flex-col items-center gap-5" {@attach listen}>
	<div class="flex h-6 items-center gap-3" aria-live="polite" aria-label={`${value.length}`}>
		{#each { length: Math.max(4, value.length) }, i (i)}
			<span
				class={[
					'size-4 rounded-full border-2 transition-colors',
					i < value.length ? 'border-accent bg-accent' : 'border-line bg-transparent',
					{ 'border-danger': !!error }
				]}
			></span>
		{/each}
	</div>
	{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
	<div class="grid w-full max-w-64 grid-cols-3 gap-3">
		{#each KEYS as digit (digit)}{@render key(digit)}{/each}
		<span></span>
		{@render key('0')}
		<button
			type="button"
			{disabled}
			aria-label={t('parental.deleteDigit')}
			class="flex h-14 items-center justify-center rounded-xl text-muted transition-colors hover:bg-surface-2 hover:text-text focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50"
			onclick={erase}
		>
			<Delete size={22} />
		</button>
	</div>
</div>
