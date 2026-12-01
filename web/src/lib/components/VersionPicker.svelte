<script lang="ts">
	import { choosePreferredVersion, versionName, versionOptions } from '#lib/versions.ts';
	import { errorMessage, t, type Schemas } from '@kinovna/core';
	import { Button, toast } from '@kinovna/ui';
	import { ChevronDown, Layers } from '@lucide/svelte';
	import PlayerMenu from './PlayerMenu.svelte';

	/**
	 * Choice of the version „Play“ uses; remembered for the user (for a series all episodes).
	 * `page` = button next to Play in the detail, `player` = icon in the player bar.
	 */
	let {
		itemId,
		versions,
		selected,
		variant = 'page',
		onchosen
	}: {
		itemId: string;
		versions: Schemas['VersionDto'][];
		/** Remembered version (`ItemDto.preferred_version_id`), `null` = automatic. */
		selected: string | null;
		variant?: 'page' | 'player';
		/** After the choice was saved (reload the detail, restart playback…). */
		onchosen: (fileId: string | null) => void;
	} = $props();

	let busy = $state(false);
	let options = $derived(versionOptions(versions));
	let current = $derived(versions.find((v) => v.id === selected));

	async function choose(fileId: string | null) {
		busy = true;
		try {
			await choosePreferredVersion(itemId, fileId);
			const chosen = versions.find((v) => v.id === fileId);
			toast.success(chosen ? t('player.versionChosen', { label: versionName(chosen) }) : t('player.versionReset'));
			onchosen(fileId);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

{#snippet pageTrigger({ open, toggle }: { open: boolean; toggle: () => void })}
	<Button size="lg" loading={busy} onclick={toggle} aria-expanded={open} title={t('player.version')}>
		{#snippet icon()}<Layers size={18} />{/snippet}
		{current ? versionName(current) : t('player.versionAuto')}
		<ChevronDown size={16} class={['transition-transform', open && 'rotate-180']} />
	</Button>
{/snippet}

{#if versions.length > 1}
	<PlayerMenu
		icon={Layers}
		title={t('player.version')}
		{options}
		{selected}
		highlight={variant === 'player' && selected !== null}
		placement="down"
		onchoose={choose}
		trigger={variant === 'page' ? pageTrigger : undefined}
	/>
{/if}
