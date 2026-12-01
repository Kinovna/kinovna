<script lang="ts">
	import { isDesktop, t } from '@kinovna/core';
	import { changeServer, desktopErrorMessage } from '@kinovna/desktop';
	import { Button, toast } from '@kinovna/ui';
	import { ArrowLeftRight } from '@lucide/svelte';

	/** Desktop app: back to the server choice. Renders nothing in a browser. */
	let { compact = false }: { compact?: boolean } = $props();

	async function change() {
		try {
			await changeServer();
		} catch (e) {
			toast.error(desktopErrorMessage(e));
		}
	}
</script>

{#if isDesktop()}
	{#if compact}
		<button
			class="rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-text"
			aria-label={t('desktop.changeServer')}
			title={t('desktop.changeServer')}
			onclick={change}
		>
			<ArrowLeftRight size={18} />
		</button>
	{:else}
		<Button variant="ghost" onclick={change}>
			{#snippet icon()}<ArrowLeftRight size={16} />{/snippet}
			{t('desktop.changeServer')}
		</Button>
	{/if}
{/if}
