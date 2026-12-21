<script lang="ts">
	import type { Snippet } from 'svelte';
	import { X } from '@lucide/svelte';
	import { t } from '@kinovna/core';

	/**
	 * Modal dialog built on native `<dialog>` (focus trap, Escape, backdrop). A click on the
	 * backdrop does not close it: a stray click next to a form must not throw away what was typed;
	 * it closes with the cross, Escape or its own buttons.
	 */
	let {
		open = $bindable(false),
		title,
		size = 'md',
		children,
		actions,
		onclose
	}: {
		open?: boolean;
		title: string;
		size?: 'sm' | 'md' | 'lg' | 'xl';
		children: Snippet;
		actions?: Snippet;
		onclose?: () => void;
	} = $props();

	function sync(dialog: HTMLDialogElement) {
		if (open && !dialog.open) dialog.showModal();
		if (!open && dialog.open) dialog.close();
	}

	function close() {
		open = false;
		onclose?.();
	}
</script>

<dialog
	{@attach sync}
	onclose={() => open && close()}
	class={[
		// pointer-events-auto: dialog otevřený z prvku s pointer-events-none (skrytá lišta přehrávače) zůstane klikatelný
		'pointer-events-auto m-auto w-[calc(100%-2rem)] rounded-2xl border border-line bg-surface p-0 text-text shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-sm',
		{ 'max-w-sm': size === 'sm', 'max-w-lg': size === 'md', 'max-w-3xl': size === 'lg', 'max-w-5xl': size === 'xl' }
	]}
>
	{#if open}
		<div class="flex items-center justify-between gap-4 border-b border-line px-6 py-4">
			<h2 class="text-lg font-semibold">{title}</h2>
			<button
				type="button"
				class="rounded-lg p-1.5 text-muted hover:bg-surface-2 hover:text-text"
				aria-label={t('common.close')}
				onclick={close}
			>
				<X size={18} />
			</button>
		</div>
		<div class="max-h-[70vh] overflow-y-auto px-6 py-5">
			{@render children()}
		</div>
		{#if actions}
			<div class="flex justify-end gap-2 border-t border-line px-6 py-4">
				{@render actions()}
			</div>
		{/if}
	{/if}
</dialog>
