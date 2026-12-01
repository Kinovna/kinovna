<script lang="ts">
	import { actionIcon } from '@kinovna/ui/icons';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, toast } from '@kinovna/ui';
	import { invalidateAll } from '$app/navigation';
	import ActionDialog from './ActionDialog.svelte';

	type Action = Schemas['ItemActionDto'];

	/**
	 * Actions offered by server extensions (`ItemActionProvider`). An action with `input_schema`
	 * asks for its input in a form first. `page` = buttons in the detail, `player` = icons in the
	 * player bar (the detail is not reloaded there).
	 */
	let {
		itemId,
		actions,
		variant = 'page',
		onform
	}: {
		itemId: string;
		actions: Action[];
		variant?: 'page' | 'player';
		/** A form is opening (the player pauses). */
		onform?: () => void;
	} = $props();

	let running = $state<string | null>(null);
	/** Action whose form is open. */
	let asking = $state.raw<Action | null>(null);

	function start(action: Action) {
		if (action.input_schema) {
			onform?.();
			asking = action;
		} else void invoke(action, {});
	}

	async function invoke(action: Action, body: Record<string, unknown>) {
		running = action.id;
		try {
			const result = await unwrap(
				session.client.POST('/api/v1/items/{id}/actions/{action_id}', {
					params: { path: { id: itemId, action_id: action.id } },
					// input per the action's `input_schema`; OpenAPI describes it only as a generic object
					body: body as never
				})
			);
			asking = null;
			toast.success(result.message ?? t('item.actionDone'));
			if (result.refresh && variant === 'page') await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			running = null;
		}
	}
</script>

{#each actions as action (action.provider + action.id)}
	{@const Icon = actionIcon(action.icon)}
	{#if variant === 'player'}
		<button
			class="rounded-full p-2 hover:bg-white/10 disabled:opacity-50"
			disabled={running !== null}
			aria-label={action.label}
			title={action.label}
			onclick={() => start(action)}
		>
			<Icon size={22} />
		</button>
	{:else}
		<Button variant="ghost" loading={running === action.id} disabled={running !== null} onclick={() => start(action)}>
			{#snippet icon()}<Icon size={16} />{/snippet}
			{action.label}
		</Button>
	{/if}
{/each}

{#if asking}
	{#key asking}
		<ActionDialog
			action={asking}
			busy={running !== null}
			onsubmit={(values) => asking && invoke(asking, values)}
			onclose={() => (asking = null)}
		/>
	{/key}
{/if}
