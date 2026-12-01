<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { Badge } from '@kinovna/ui';

	/** Sharing state and source of a list (everyone / specific users / your edit rights / plugin). */
	let { list }: { list: Schemas['ListDto'] } = $props();
</script>

{#if list.visibility === 'shared'}<Badge tone="info">{t('lists.sharedBadge')}</Badge>{/if}
{#if list.visibility === 'shared_edit'}<Badge tone="info">{t('lists.everyoneEditBadge')}</Badge>{/if}
{#if list.share_count > 0}<Badge tone="info">{t('lists.sharedWith', { count: list.share_count })}</Badge>{/if}
{#if !list.own && list.can_edit && list.visibility !== 'shared_edit'}<Badge>{t('lists.canEditBadge')}</Badge>{/if}
{#if list.source}<Badge>{list.source}</Badge>{/if}
