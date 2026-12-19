<script lang="ts">
	import { actionIcon } from '@kinovna/ui/icons';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { toast } from '@kinovna/ui';
	import ActionDialog from './ActionDialog.svelte';

	type Action = Schemas['TrackActionDto'];

	/**
	 * Extension actions on one track of a version (`capabilities.track_actions`), e.g. "Translate
	 * subtitles". Small icon buttons next to the track; an action with `input_schema` asks first.
	 */
	let {
		itemId,
		fileId,
		trackRef,
		actions,
		ondone
	}: {
		itemId: string;
		fileId: string;
		/** `emb_<file>_<index>` or `ext_<id>`. */
		trackRef: string;
		actions: Action[];
		/** The action asked to reload the detail. */
		ondone: () => void;
	} = $props();

	let running = $state<string | null>(null);
	let asking = $state.raw<Action | null>(null);

	function start(action: Action) {
		if (action.input_schema) asking = action;
		else void invoke(action, {});
	}

	async function invoke(action: Action, input: Record<string, unknown>) {
		running = action.provider + action.id;
		try {
			const result = await unwrap(
				session.client.POST('/api/v1/items/{id}/track-actions/{provider}/{action_id}', {
					params: { path: { id: itemId, provider: action.provider, action_id: action.id } },
					body: { file_id: fileId, track_ref: trackRef, input }
				})
			);
			asking = null;
			toast.success(result.message ?? t('item.actionDone'));
			if (result.refresh) ondone();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			running = null;
		}
	}
</script>

{#each actions as action (action.provider + action.id)}
	{@const Icon = actionIcon(action.icon)}
	<button
		class="rounded p-1 text-faint opacity-0 group-hover:opacity-100 hover:text-text focus:opacity-100 disabled:opacity-50"
		aria-label={action.label}
		title={action.label}
		disabled={running !== null}
		onclick={() => start(action)}
	>
		<Icon size={14} />
	</button>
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
