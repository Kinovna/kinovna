<script lang="ts">
	import { i18n, t } from '@kinovna/core';
	import {
		BookOpen,
		CalendarClock,
		FolderOpen,
		FolderPen,
		Globe,
		LibraryBig,
		ListChecks,
		MonitorCog,
		PenLine,
		ScrollText,
		ShieldQuestion,
		Users
	} from '@lucide/svelte';
	import type { Component } from 'svelte';

	/** Permissions a plugin asks for or was granted (`library.read`, `files.write`, `network`…). */
	let { permissions, compact = false }: { permissions: string[]; compact?: boolean } = $props();

	const ICONS: Record<string, Component<{ size?: number; class?: string }>> = {
		'library.read': BookOpen,
		'library.write': PenLine,
		'library.import': LibraryBig,
		lists: ListChecks,
		'users.read': Users,
		'users.access': CalendarClock,
		'files.read': FolderOpen,
		'files.write': FolderPen,
		network: Globe,
		'system.read': ScrollText,
		'system.manage': MonitorCog
	};

	function label(permission: string): string {
		const key = `plugins.perm.${permission.replaceAll('.', '_')}`;
		return i18n.has(key) ? t(key) : permission;
	}
</script>

{#if permissions.length === 0}
	<p class="text-sm text-muted">{t('plugins.noPermissions')}</p>
{:else}
	<ul class={['flex', compact ? 'flex-wrap gap-x-3 gap-y-1' : 'flex-col gap-2']}>
		{#each permissions as permission (permission)}
			{@const Icon = ICONS[permission] ?? ShieldQuestion}
			<li class={['flex items-center gap-2', compact ? 'text-xs text-muted' : 'text-sm text-text']}>
				<Icon size={compact ? 13 : 16} class="shrink-0 text-accent" />
				{label(permission)}
			</li>
		{/each}
	</ul>
{/if}
