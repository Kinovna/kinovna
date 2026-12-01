<script lang="ts">
	import { Lock } from '@lucide/svelte';
	import { errorMessage, t } from '@kinovna/core';
	import Button from './Button.svelte';
	import Dialog from './Dialog.svelte';
	import PinPad from './PinPad.svelte';
	import { pinState } from './pin.svelte';

	/** PIN dialog for {@link askPin}; rendered by DialogHost. */
	let pending = $derived(pinState.current);
	let pin = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function submit() {
		if (!pending || busy || pin.length < 4) return;
		busy = true;
		try {
			error = await pending.submit(pin);
			if (error === null) {
				reset();
				pinState.finish(true);
			} else {
				pin = '';
			}
		} catch (e) {
			error = errorMessage(e);
			pin = '';
		} finally {
			busy = false;
		}
	}

	function reset() {
		pin = '';
		error = null;
	}

	function cancel() {
		reset();
		pinState.finish(false);
	}

	/** Chyba zůstane vidět, dokud se nezačne psát nový PIN. */
	let shownError = $derived(pin.length === 0 ? error : null);
</script>

{#if pending}
	<Dialog open title={pending.title} size="sm" onclose={cancel}>
		<div class="flex flex-col items-center gap-5">
			<span class="flex items-center justify-center rounded-full bg-accent/15 p-3 text-accent"><Lock size={24} /></span>
			<p class="text-center text-sm text-muted">{pending.message}</p>
			<PinPad bind:value={pin} error={shownError} disabled={busy} onsubmit={submit} />
		</div>
		{#snippet actions()}
			<Button variant="ghost" onclick={cancel}>{t('common.cancel')}</Button>
			<Button variant="primary" loading={busy} disabled={pin.length < 4} onclick={submit}>{pending.confirmLabel ?? t('parental.unlock')}</Button>
		{/snippet}
	</Dialog>
{/if}
