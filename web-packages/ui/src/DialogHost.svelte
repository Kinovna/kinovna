<script lang="ts">
	import { CircleAlert, CircleCheck, Info, X } from '@lucide/svelte';
	import { t } from '@kinovna/core';
	import Button from './Button.svelte';
	import Dialog from './Dialog.svelte';
	import PinDialog from './PinDialog.svelte';
	import { confirmState } from './confirm.svelte';
	import { toasts } from './toast.svelte';

	/** Renders confirmation and PIN dialogs and toasts. Mount once in the root layout. */
	let pending = $derived(confirmState.current);
</script>

{#if pending}
	<Dialog open title={pending.title} size="sm" onclose={() => confirmState.answer(false)}>
		<p class="text-sm text-muted">{pending.message}</p>
		{#snippet actions()}
			<Button variant="ghost" onclick={() => confirmState.answer(false)}>{t('common.cancel')}</Button>
			<Button variant={pending.danger ? 'danger' : 'primary'} onclick={() => confirmState.answer(true)}>
				{pending.confirmLabel ?? t('common.confirm')}
			</Button>
		{/snippet}
	</Dialog>
{/if}

<PinDialog />

<div class="pointer-events-none fixed right-4 bottom-4 z-50 flex w-96 max-w-[calc(100%-2rem)] flex-col gap-2" aria-live="polite">
	{#each toasts.items as item (item.id)}
		<div
			class={[
				'pointer-events-auto flex items-start gap-3 rounded-xl border bg-surface/95 px-4 py-3 text-sm shadow-xl backdrop-blur',
				{
					'border-success/40': item.kind === 'success',
					'border-danger/40': item.kind === 'error',
					'border-line': item.kind === 'info'
				}
			]}
			role={item.kind === 'error' ? 'alert' : 'status'}
		>
			{#if item.kind === 'success'}
				<CircleCheck size={18} class="mt-0.5 shrink-0 text-success" />
			{:else if item.kind === 'error'}
				<CircleAlert size={18} class="mt-0.5 shrink-0 text-danger" />
			{:else}
				<Info size={18} class="mt-0.5 shrink-0 text-accent" />
			{/if}
			<p class="flex-1 text-text">{item.message}</p>
			<button class="text-muted hover:text-text" aria-label={t('common.close')} onclick={() => toasts.dismiss(item.id)}>
				<X size={16} />
			</button>
		</div>
	{/each}
</div>
